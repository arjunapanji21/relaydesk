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

/// Stable 16-byte webview profile identifier for one isolation seed
/// (account id, or a browser partition name).
///
/// Root cause of the shared-session bug (Arjuna, 2026-12-26): on macOS
/// `WebviewBuilder::data_directory` does NOT isolate website data —
/// wry's WKWebView falls back to `WKWebsiteDataStore.defaultDataStore`
/// unless a data-store/profile identifier is given (macOS 14+), so
/// every worker shared one cookie store and signing account 2 in
/// silently switched account 1. Tauri 2.13 `profile_identifier` maps
/// to `WKWebsiteDataStore(forIdentifier:)` on macOS and a WebView2
/// named profile on Windows; Linux keeps using `data_directory`.
/// Derived deterministically (SHA-256 of a namespaced seed, UUID
/// version-5/variant bits set) so the same account reopens the same
/// store across restarts, and different accounts never collide.
pub fn profile_identifier(seed: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("relaydesk-profile-v1:{seed}").as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id[6] = (id[6] & 0x0f) | 0x50; // UUID version 5
    id[8] = (id[8] & 0x3f) | 0x80; // RFC 4122 variant
    id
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
/// Round 7 (2026-12-17, Arjuna's direction after the heuristic
/// clicked Attach and opened Finder; diag "clicked-heuristic-
/// retry4, fill=execCommand, buttons=[Attach file]"): sending is
/// Enter-only — fill the input, press Enter, read the reply
/// bubble, send it back. All button clicking (selector and
/// heuristic) is removed.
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
    format!(
        r#"(function () {{
  var candidates = document.querySelectorAll({input_sel});
  var input = null;
  for (var i = 0; i < candidates.length; i++) {{
    if (candidates[i].getClientRects().length) {{ input = candidates[i]; break; }}
  }}
  if (!input && candidates.length) input = candidates[0];
  var text = {prompt_json};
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
  // Send with Enter only (Arjuna, 2026-12-17): input filled ->
  // press Enter -> read the reply bubble -> back to the relay
  // chat. Button clicking is gone entirely: the heuristic kept
  // finding only the Attach button near muse.ai's composer and
  // clicking it opened Finder (diag: "clicked-heuristic-retry4,
  // buttons=[Attach file]"). No send button, no stop button.
  function submit() {{
    input.focus();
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
  // Framework state may lag the fill, so keep pressing Enter for a
  // few seconds until the composer clears.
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
          reportDiag(action, composerText().indexOf(text) === -1,
            "fill=" + fillMethod);
        }}, 700);
      }}
    }}, delay);
  }});
  return "injected";
}})();
"#,
        input_sel = input_sel,
        prompt_json = prompt_json,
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
    var nodes = Array.prototype.slice.call(
      document.querySelectorAll(messageSelector));
    var last = nodes.length ? nodes[nodes.length - 1] : null;
    return {{
      count: nodes.length,
      nodes: nodes,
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
    // Collect EVERY bubble that appeared since the prompt was sent
    // (2026-12-17): providers often reply in more than one bubble —
    // text, then an image, then more text — and reading only the
    // last bubble drops the earlier parts. When no new node exists
    // but the last bubble's text changed (streaming into an
    // existing node), that bubble is the reply.
    var fresh = now.nodes.slice(baseline.count);
    if (fresh.length === 0 && now.last &&
        now.text.trim() !== "" && now.text !== baseline.text) {{
      fresh = [now.last];
    }}
    var texts = [];
    var hrefs = [];
    var images = [];
    fresh.forEach(function (node) {{
      // Never relay the user's own prompt back as the reply: some
      // drivers' message selector also matches user nodes.
      var author = node.getAttribute("data-message-author") ||
        node.getAttribute("data-message-author-role") || "";
      if (author === "user") return;
      var t = (node.innerText || "").trim();
      if (t) texts.push(t);
      node.querySelectorAll("a[href]").forEach(function (a) {{
        if (a.href && hrefs.indexOf(a.href) === -1) hrefs.push(a.href);
      }});
      // Relay AI-generated pictures too, not just the caption
      // (2026-12-17: image reply arrived as text only). Skip tiny
      // icons/avatars; cap count and data-URL size.
      node.querySelectorAll("img").forEach(function (img) {{
        var src = img.currentSrc || img.src || "";
        if (!src || images.length >= 8) return;
        if (src.indexOf("http") !== 0 && src.indexOf("data:image") !== 0) return;
        if (src.length > 3000000) return;
        if (img.naturalWidth && img.naturalWidth < 64) return;
        if (images.indexOf(src) === -1) images.push(src);
      }});
    }});
    var replyText = texts.join("\n\n");
    if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {{
      window.__TAURI_INTERNALS__.invoke("worker_report_result", {{
        payload: {{
          account_id: accountId,
          queue_id: queueId,
          generating: generating,
          text: replyText,
          hrefs: hrefs,
          images: images,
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
    login_state_script_manual(driver, account_id, false)
}

/// Selector health probe (2026-12-17): besides the login signals, it
/// reports whether the chat input and reply-bubble selectors still
/// match, so a provider DOM change surfaces as "Perlu kalibrasi"
/// instead of a silent 180s reply timeout. `manual` marks a
/// user-triggered check (immediate verdict, no debounce).
pub fn login_state_script_manual(driver: &SiteDriverDetail, account_id: &str, manual: bool) -> String {
    let input_sel = serde_json::to_string(&driver.input_selector).unwrap_or_default();
    let message_sel = serde_json::to_string(&driver.message_selector).unwrap_or_default();
    let account_json = serde_json::to_string(account_id).unwrap_or_default();
    format!(
        r#"(function () {{
  var signedIn = !!document.querySelector({input_sel});
  var loginForm = !!document.querySelector('input[type="password"]');
  var messageCount = 0;
  try {{ messageCount = document.querySelectorAll({message_sel}).length; }} catch (e) {{}}
  // Display-name extraction (2026-12-26): after sign-in, read the
  // agent/account name the provider itself shows, so the user does
  // not type it manually. Heuristics only, honest null when unsure —
  // generic product words and UI labels are rejected, never invented.
  var displayName = null;
  if (signedIn && !loginForm) {{
    var GENERIC = {{ "muse":1,"muse ai":1,"chatgpt":1,"claude":1,"gemini":1,"perplexity":1,
      "new chat":1,"chat":1,"settings":1,"profile":1,"account":1,"agent":1,"home":1,
      "sign in":1,"log in":1,"login":1,"menu":1,"search":1,"history":1,"upgrade":1 }};
    var clean = function (s) {{
      if (!s) return null;
      s = String(s).replace(/\s+/g, " ").trim();
      if (s.length < 2 || s.length > 40) return null;
      if (s.indexOf("@") >= 0) return null;
      if (GENERIC[s.toLowerCase()]) return null;
      return s;
    }};
    var candidates = [];
    var pushText = function (sel) {{
      try {{
        var els = document.querySelectorAll(sel);
        for (var i = 0; i < els.length && i < 5; i++) {{
          candidates.push(els[i].getAttribute("aria-label"));
          candidates.push(els[i].textContent);
        }}
      }} catch (e) {{}}
    }};
    pushText('[data-testid*="agent-name" i], [data-testid*="profile-name" i], [data-testid*="user-name" i], [class*="agent-name" i], [class*="profile-name" i], [class*="user-name" i]');
    // aria-labels like "Open profile menu for Luna" / "Luna profile".
    try {{
      var labelled = document.querySelectorAll('[aria-label*="profile" i], [aria-label*="account" i], [aria-label*="agent" i]');
      for (var j = 0; j < labelled.length && j < 20; j++) {{
        var label = labelled[j].getAttribute("aria-label") || "";
        var m = label.match(/(?:profile|account|agent)(?: menu)? (?:for|of) (.+)$/i)
             || label.match(/^(.+?) (?:profile|account|agent)(?: menu)?$/i);
        if (m) candidates.push(m[1]);
      }}
    }} catch (e) {{}}
    // Document title patterns: "Luna | Muse", "Muse — Luna".
    try {{
      var parts = String(document.title || "").split(/[|\u2014\u2013-]/);
      for (var k = 0; k < parts.length; k++) candidates.push(parts[k]);
    }} catch (e) {{}}
    for (var c = 0; c < candidates.length; c++) {{
      displayName = clean(candidates[c]);
      if (displayName) break;
    }}
  }}
  if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {{
    window.__TAURI_INTERNALS__.invoke("worker_report_login_state", {{
      payload: {{
        account_id: {account_json},
        signed_in: signedIn,
        login_form: loginForm,
        input_found: signedIn,
        message_count: messageCount,
        display_name: displayName,
        manual: {manual}
      }}
    }}).catch(function () {{}});
  }}
}})();
"#,
        input_sel = input_sel,
        message_sel = message_sel,
        account_json = account_json,
        manual = if manual { "true" } else { "false" }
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
    fn profile_identifier_is_stable_and_distinct_per_account() {
        // Same account -> same store across restarts; different
        // accounts -> different stores (shared-session bug 2026-12-26).
        assert_eq!(profile_identifier("acc-1"), profile_identifier("acc-1"));
        assert_ne!(profile_identifier("acc-1"), profile_identifier("acc-2"));
        assert_ne!(
            profile_identifier("acc-1"),
            profile_identifier("browser:partitions/browser_direct")
        );
        let id = profile_identifier("acc-1");
        assert_eq!(id[6] >> 4, 5, "UUID version 5 bits");
        assert_eq!(id[8] >> 6, 0b10, "RFC 4122 variant bits");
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
        // Enter-only sending (round 7): no button clicking at all.
        assert!(!s.contains("send-button"));
        assert!(!s.contains(".click()"));
        // JSON-escaped: no raw newline or unescaped quote inside the literal.
        assert!(s.contains("say \\\"hi\\\"\\nnew line"));
        assert!(s.contains("execCommand"));
        assert!(s.contains("InputEvent"));
        // React-controlled inputs need the native prototype setter.
        assert!(s.contains("HTMLTextAreaElement.prototype"));
        assert!(s.contains("getOwnPropertyDescriptor"));
    }

    #[test]
    fn inject_script_sends_with_enter_only() {
        let d = driver();
        let s = inject_script(&d, "hello", "acc-1", "q-1");
        assert!(s.contains("KeyboardEvent"));
        assert!(s.contains("\"Enter\""));
        assert!(s.contains("keyCode"), "forced for WebKit");
        assert!(!s.contains("heuristicButton"));
        assert!(!s.contains(".click()"), "never clicks Attach/send buttons");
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
        assert!(s.contains("display_name: displayName"), "probe reports extracted name");
        assert!(s.contains("agent-name"), "name heuristics present");
    }
}
