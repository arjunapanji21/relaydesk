//! Visual element picker (M5, DESIGN.md §3.5, PRD FR-AGENT-04).
//!
//! Inside the account drawer, **Calibrate Selectors** lets the user
//! click the chat input box, send button, streaming indicator, and
//! assistant message container of a provider page to record custom CSS
//! selectors — without editing code. The selectors are persisted in
//! `ai_accounts.custom_selectors_json` and override the driver's
//! built-in selectors for that account.
//!
//! How it works, end to end:
//! 1. The desktop UI calls `start_picker` on an open account view.
//!    Rust injects `picker_overlay_script(step)` into the worker
//!    webview with `.eval()` (worker_host.rs).
//! 2. The overlay highlights the hovered element with a `2px solid
//!    #2563EB` outline (the DESIGN.md accent) and, on click, invokes
//!    the `picker_element_picked` command with the element's tag, id,
//!    classes, and position.
//! 3. The command handler verifies the caller is that worker's own
//!    webview (`worker-<account_id>`, same check as
//!    `worker_report_result`) and records the pick in a `PickerSession`.
//! 4. The UI advances through the steps (submit and streaming
//!    indicator are skippable), then saves the collected selectors.
//!
//! The picker never trusts the page for anything else: the command
//! only accepts a selector built by `build_selector` from the
//! element's own attributes, and the session is keyed by account id,
//! so one worker's picks can never land on another account.

use std::collections::HashMap;

use rusqlite::{params, Connection, Result as SqlResult};
use serde::{Deserialize, Serialize};

/// One calibration step, in the order DESIGN.md §3.5 lists them.
/// Submit and the streaming indicator are optional (skippable);
/// the input box and the message container are required.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerStep {
    Input,
    Submit,
    GeneratingIndicator,
    Message,
}

impl PickerStep {
    pub fn label(&self) -> &'static str {
        match self {
            PickerStep::Input => "Chat input box",
            PickerStep::Submit => "Send button",
            PickerStep::GeneratingIndicator => "Streaming stop button",
            PickerStep::Message => "Assistant response bubble",
        }
    }

    pub fn skippable(&self) -> bool {
        matches!(self, PickerStep::Submit | PickerStep::GeneratingIndicator)
    }

    pub fn next(&self) -> Option<PickerStep> {
        match self {
            PickerStep::Input => Some(PickerStep::Submit),
            PickerStep::Submit => Some(PickerStep::GeneratingIndicator),
            PickerStep::GeneratingIndicator => Some(PickerStep::Message),
            PickerStep::Message => None,
        }
    }

    pub fn all() -> [PickerStep; 4] {
        [
            PickerStep::Input,
            PickerStep::Submit,
            PickerStep::GeneratingIndicator,
            PickerStep::Message,
        ]
    }
}

/// The custom selectors a calibration produces. `None` submit /
/// generating-indicator selectors mean "fall back to the driver's
/// built-in selector (or Enter / no indicator)".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomSelectors {
    pub input_selector: String,
    pub submit_selector: Option<String>,
    pub message_selector: String,
    pub generating_indicator_selector: Option<String>,
}

/// One element the user clicked, as reported by the overlay script.
/// `nth_of_type` disambiguates repeated elements (`:nth-of-type(n)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElementInfo {
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub nth_of_type: u32,
    pub text_hint: Option<String>,
}

/// Build a deterministic CSS selector for a picked element:
/// * an element id wins (`#id` — unique by definition);
/// * otherwise `tag.class1.class2` with at most the first two usable
///   classes (alphanumeric, `-`, `_` only — anything else is dropped,
///   never trusted into the selector);
/// * `:nth-of-type(n)` is appended ONLY when the element has no usable
///   class. With classes present it is harmful: a calibrated reply
///   bubble `div.hatch-chat-groupable-bubble:nth-of-type(1)` matches
///   one specific OLD bubble forever, so the observer's baseline never
///   changes and no new reply is ever reported (2026-12-15 real-device
///   bug). Without nth, the selector matches every bubble and the
///   observer reads the latest one.
/// The result is always a single simple selector, never a combinator.
pub fn build_selector(info: &ElementInfo) -> String {
    let tag = sanitize_tag(&info.tag);
    if let Some(id) = info.id.as_deref().filter(|s| !s.trim().is_empty()) {
        let clean: String = id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !clean.is_empty() {
            return format!("#{clean}");
        }
    }
    let mut sel = tag;
    let mut class_count = 0;
    for class in info.classes.iter().take(2) {
        let clean: String = class
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !clean.is_empty() {
            sel.push('.');
            sel.push_str(&clean);
            class_count += 1;
        }
    }
    if class_count == 0 {
        sel.push_str(&format!(":nth-of-type({})", info.nth_of_type.max(1)));
    }
    sel
}

fn sanitize_tag(tag: &str) -> String {
    let lower = tag.trim().to_ascii_lowercase();
    if lower.is_empty()
        || !lower
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return "div".to_string();
    }
    lower
}

/// The overlay script injected into a worker webview for one step
/// (DESIGN.md §3.5). Hovering highlights the element with a `2px
/// solid #2563EB` outline and a step label chip; clicking captures
/// the element and invokes `picker_element_picked`; `Escape` cancels
/// (the overlay removes itself, no command is sent — the UI's Stop
/// button is the main cancel path).
pub fn picker_overlay_script(step: PickerStep, account_id: &str) -> String {
    let step_json = serde_json::to_string(&step).unwrap_or_else(|_| "\"input\"".to_string());
    let account_json = serde_json::to_string(account_id).unwrap_or_default();
    let label = step.label();
    format!(
        r#"(function () {{
  if (window.__relayPicker) window.__relayPicker.remove();
  var step = {step_json};
  var accountId = {account_json};
  var label = {label_json};
  var hovered = null;
  var chip = document.createElement("div");
  chip.textContent = "RelayDesk picker — click the " + label + " to record it (the click will not send anything; Esc to cancel)";
  chip.style.cssText = "position:fixed;top:8px;left:50%;transform:translateX(-50%);z-index:2147483647;background:#2563EB;color:#fff;font:600 13px Inter,sans-serif;padding:6px 12px;border-radius:9999px;pointer-events:none;box-shadow:0 2px 8px rgba(0,0,0,.25)";
  document.body.appendChild(chip);
  function classesOf(el) {{
    var out = [];
    if (el.classList) el.classList.forEach(function (c) {{ out.push(c); }});
    return out;
  }}
  function nthOfType(el) {{
    var n = 1;
    var sib = el.previousElementSibling;
    while (sib) {{ if (sib.tagName === el.tagName) n++; sib = sib.previousElementSibling; }}
    return n;
  }}
  function onMove(e) {{
    var el = e.target;
    if (!el || el === chip || el === document.body || el === document.documentElement) return;
    if (el.closest) {{
      if (step === "submit") {{
        el = el.closest('button, [role="button"], a, input[type="submit"]') || el;
      }} else if (step === "input") {{
        el = el.closest('textarea, input, [contenteditable="true"]') || el;
      }}
    }}
    if (hovered && hovered !== el) hovered.style.outline = "";
    hovered = el;
    el.style.outline = "2px solid #2563EB";
    el.style.outlineOffset = "1px";
  }}
  function onClick(e) {{
    e.preventDefault();
    e.stopPropagation();
    var el = e.target;
    if (!el || el === chip) return;
    // Record the interactive element, not the icon inside it: a
    // click on an icon-only send button lands on its svg/path, and
    // a selector for that never matches the button (2026-12-15:
    // Arjuna clicked send during calibration and nothing recorded
    // usefully). Message/generating steps keep the clicked element.
    if (el.closest) {{
      if (step === "submit") {{
        el = el.closest('button, [role="button"], a, input[type="submit"]') || el;
      }} else if (step === "input") {{
        el = el.closest('textarea, input, [contenteditable="true"]') || el;
      }}
    }}
    var info = {{
      tag: el.tagName ? el.tagName.toLowerCase() : "div",
      id: el.id || null,
      classes: classesOf(el),
      nth_of_type: nthOfType(el),
      text_hint: (el.innerText || "").slice(0, 80) || null
    }};
    cleanup();
    if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {{
      window.__TAURI_INTERNALS__.invoke("picker_element_picked", {{
        payload: {{
          account_id: accountId,
          step: step,
          element: info
        }}
      }}).catch(function () {{}});
    }}
  }}
  function onKey(e) {{
    if (e.key === "Escape") cleanup();
  }}
  function cleanup() {{
    document.removeEventListener("mousemove", onMove, true);
    document.removeEventListener("click", onClick, true);
    document.removeEventListener("keydown", onKey, true);
    if (chip.parentNode) chip.parentNode.removeChild(chip);
    if (hovered) hovered.style.outline = "";
    window.__relayPicker = null;
  }}
  document.addEventListener("mousemove", onMove, true);
  document.addEventListener("click", onClick, true);
  document.addEventListener("keydown", onKey, true);
  window.__relayPicker = {{ remove: cleanup }};
}})();
"#,
        step_json = step_json,
        account_json = account_json,
        label_json = serde_json::to_string(label).unwrap_or_default(),
    )
}

/// Remove a live picker overlay from a worker webview (the script
/// exposes `window.__relayPicker.remove()`).
pub fn picker_remove_script() -> String {
    "if (window.__relayPicker) window.__relayPicker.remove();".to_string()
}

/// One in-progress calibration, keyed by account id in the Tauri
/// side's `PickerRuntime`. The session is the only place picks live
/// before the user saves them — nothing is written to SQLite until
/// `to_custom_selectors` succeeds.
#[derive(Debug, Clone)]
pub struct PickerSession {
    pub account_id: String,
    pub current: PickerStep,
    pub picked: HashMap<PickerStep, String>,
}

impl PickerSession {
    pub fn new(account_id: &str) -> Self {
        Self {
            account_id: account_id.to_string(),
            current: PickerStep::Input,
            picked: HashMap::new(),
        }
    }

    /// Record a pick for the current step and advance. Returns the
    /// next step, or `None` when the last step was picked.
    pub fn pick(&mut self, info: &ElementInfo) -> Option<PickerStep> {
        let selector = build_selector(info);
        self.picked.insert(self.current, selector);
        self.current = self.current.next()?;
        Some(self.current)
    }

    /// Skip the current step (only allowed for skippable steps).
    /// Returns the next step, or `None` when the last step was skipped.
    pub fn skip(&mut self) -> Result<Option<PickerStep>, String> {
        if !self.current.skippable() {
            return Err(format!(
                "{} is required and cannot be skipped",
                self.current.label()
            ));
        }
        self.current = match self.current.next() {
            Some(next) => next,
            None => return Ok(None),
        };
        Ok(Some(self.current))
    }

    pub fn is_complete(&self) -> bool {
        // Complete once both required steps are picked. `pick` leaves
        // `current` on the last step when there is no next step, so no
        // separate "finished" flag is needed.
        self.picked.contains_key(&PickerStep::Input)
            && self.picked.contains_key(&PickerStep::Message)
    }

    /// The selectors to save. Fails honestly when a required step is
    /// missing instead of inventing a selector.
    pub fn to_custom_selectors(&self) -> Result<CustomSelectors, String> {
        let input = self
            .picked
            .get(&PickerStep::Input)
            .cloned()
            .ok_or("Chat input box was not picked yet")?;
        let message = self
            .picked
            .get(&PickerStep::Message)
            .cloned()
            .ok_or("Assistant response bubble was not picked yet")?;
        Ok(CustomSelectors {
            input_selector: input,
            submit_selector: self.picked.get(&PickerStep::Submit).cloned(),
            message_selector: message,
            generating_indicator_selector: self
                .picked
                .get(&PickerStep::GeneratingIndicator)
                .cloned(),
        })
    }
}

/// Persist calibrated selectors for one account
/// (`ai_accounts.custom_selectors_json`, DATABASE.md §3.2).
pub fn save_custom_selectors(
    conn: &Connection,
    account_id: &str,
    selectors: &CustomSelectors,
) -> SqlResult<()> {
    let json = serde_json::to_string(selectors).unwrap_or_else(|_| "{}".to_string());
    conn.execute(
        "UPDATE ai_accounts SET custom_selectors_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![json, crate::util::now_ms(), account_id],
    )?;
    Ok(())
}

/// The saved custom selectors for one account, or `None` when the
/// account has never been calibrated (or the stored JSON is corrupt —
/// a corrupt row is treated as "not calibrated", never as an error
/// that blocks the account view).
pub fn get_custom_selectors(
    conn: &Connection,
    account_id: &str,
) -> SqlResult<Option<CustomSelectors>> {
    let json: Option<Option<String>> = conn
        .query_row(
            "SELECT custom_selectors_json FROM ai_accounts WHERE id = ?1",
            params![account_id],
            |row| row.get(0),
        )
        .ok();
    let Some(Some(json)) = json else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&json).ok())
}

/// Strip `:nth-of-type(n)` from a selector calibrated by an older
/// build. Saved selectors from before the 2026-12-15 fix pin the reply
/// bubble to one specific old node; generalising at load time repairs
/// those calibrations without forcing the user to recalibrate. A
/// selector that becomes empty (never produced by `build_selector`)
/// is returned unchanged.
pub fn generalize_selector(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let mut rest = selector;
    while let Some(idx) = rest.find(":nth-of-type(") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + ":nth-of-type(".len()..];
        match after.find(')') {
            Some(end) => rest = &after[end + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        selector.to_string()
    } else {
        trimmed
    }
}

/// Overlay one account's calibrated selectors onto its site driver.
/// This is the step that makes calibration real: before 2026-12-15
/// the saved selectors were displayed in the drawer but never applied,
/// so inject/observer always ran the built-in driver selectors.
/// Optional steps the user skipped keep the driver's selector.
pub fn apply_custom_selectors(
    driver: &mut crate::types::SiteDriverDetail,
    custom: &CustomSelectors,
) {
    driver.input_selector = generalize_selector(&custom.input_selector);
    if let Some(submit) = &custom.submit_selector {
        driver.submit_selector = Some(generalize_selector(submit));
    }
    driver.message_selector = generalize_selector(&custom.message_selector);
    if let Some(generating) = &custom.generating_indicator_selector {
        driver.generating_indicator_selector = Some(generalize_selector(generating));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{apply_migrations, open_db};

    fn element(tag: &str, id: Option<&str>, classes: &[&str], nth: u32) -> ElementInfo {
        ElementInfo {
            tag: tag.to_string(),
            id: id.map(str::to_string),
            classes: classes.iter().map(|s| s.to_string()).collect(),
            nth_of_type: nth,
            text_hint: None,
        }
    }

    #[test]
    fn build_selector_prefers_id_then_classes_then_nth() {
        assert_eq!(
            build_selector(&element("textarea", Some("prompt-textarea"), &[], 1)),
            "#prompt-textarea"
        );
        assert_eq!(
            build_selector(&element(
                "div",
                None,
                &["prose", "message-content"],
                3
            )),
            "div.prose.message-content"
        );
        assert_eq!(
            build_selector(&element("button", None, &[], 2)),
            "button:nth-of-type(2)"
        );
        // Only the first two classes are kept.
        assert_eq!(
            build_selector(&element("div", None, &["a", "b", "c"], 1)),
            "div.a.b"
        );
        // Junk in ids/classes is stripped, never trusted into the selector.
        assert_eq!(
            build_selector(&element("div", Some("x y\" onclick"), &["bad class"], 1)),
            "#xyonclick"
        );
        assert_eq!(
            build_selector(&element("DIV", None, &[], 1)),
            "div:nth-of-type(1)"
        );
    }

    #[test]
    fn picker_session_walks_the_steps_in_order() {
        let mut session = PickerSession::new("acc-1");
        assert_eq!(session.current, PickerStep::Input);
        // Input is required: skipping it fails.
        assert!(session.skip().is_err());
        let next = session.pick(&element("textarea", Some("prompt"), &[], 1));
        assert_eq!(next, Some(PickerStep::Submit));
        // Submit is skippable.
        let next = session.skip().unwrap();
        assert_eq!(next, Some(PickerStep::GeneratingIndicator));
        let next = session.skip().unwrap();
        assert_eq!(next, Some(PickerStep::Message));
        // Message is required: skipping it fails.
        assert!(session.skip().is_err());
        let next = session.pick(&element("div", None, &["prose"], 1));
        assert_eq!(next, None);
        let selectors = session.to_custom_selectors().unwrap();
        assert_eq!(selectors.input_selector, "#prompt");
        assert_eq!(selectors.submit_selector, None);
        assert_eq!(selectors.message_selector, "div.prose");
        assert_eq!(selectors.generating_indicator_selector, None);
    }

    #[test]
    fn picker_session_refuses_to_save_without_required_steps() {
        let mut session = PickerSession::new("acc-1");
        assert!(session.to_custom_selectors().is_err());
        session.pick(&element("textarea", Some("prompt"), &[], 1));
        assert!(session.to_custom_selectors().is_err());
    }

    #[test]
    fn overlay_script_contains_the_spec_details() {
        let script = picker_overlay_script(PickerStep::Input, "acc-1");
        assert!(script.contains("2px solid #2563EB"), "DESIGN.md §3.5 highlight");
        assert!(script.contains("picker_element_picked"));
        assert!(script.contains("acc-1"));
        assert!(script.contains("Escape"));
        assert!(script.contains("Chat input box"));
        assert!(script.contains("nth_of_type"));
        assert!(
            script.contains("closest('button"),
            "submit step records the button, not its icon"
        );
        assert!(script.contains("will not send anything"));
    }

    #[test]
    fn custom_selectors_round_trip_through_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, status, created_at, updated_at) \
             VALUES ('acc-1', 'claude_1', 'Claude 1', 'claude', 'partitions/agent_acc-1', 'idle', 1, 1)",
            [],
        )
        .unwrap();
        assert!(get_custom_selectors(&conn, "acc-1").unwrap().is_none());
        let selectors = CustomSelectors {
            input_selector: "#prompt-textarea".to_string(),
            submit_selector: Some("button.send".to_string()),
            message_selector: "div.prose:nth-of-type(1)".to_string(),
            generating_indicator_selector: None,
        };
        save_custom_selectors(&conn, "acc-1", &selectors).unwrap();
        assert_eq!(
            get_custom_selectors(&conn, "acc-1").unwrap().unwrap(),
            selectors
        );
        // Corrupt JSON is treated as "not calibrated", not an error.
        conn.execute(
            "UPDATE ai_accounts SET custom_selectors_json = 'not json' WHERE id = 'acc-1'",
            [],
        )
        .unwrap();
        assert!(get_custom_selectors(&conn, "acc-1").unwrap().is_none());
    }

    #[test]
    fn generalize_selector_strips_nth_of_type() {
        assert_eq!(
            generalize_selector("div.hatch-chat-groupable-bubble.rounded-22:nth-of-type(1)"),
            "div.hatch-chat-groupable-bubble.rounded-22"
        );
        assert_eq!(
            generalize_selector("textarea.text-text-primary.block:nth-of-type(1)"),
            "textarea.text-text-primary.block"
        );
        assert_eq!(generalize_selector("#prompt"), "#prompt");
        assert_eq!(generalize_selector("div.prose"), "div.prose");
    }

    #[test]
    fn apply_custom_selectors_overrides_driver_and_generalizes() {
        let mut driver = crate::types::SiteDriverDetail {
            id: "muse".to_string(),
            name: "Muse AI".to_string(),
            default_url: "https://muse.ai/".to_string(),
            input_selector: "textarea".to_string(),
            submit_selector: Some("button[aria-label*=\"Send\" i]".to_string()),
            message_selector: "article".to_string(),
            generating_indicator_selector: None,
            stability_ms: 3000,
            is_builtin: true,
        };
        let custom = CustomSelectors {
            input_selector: "textarea.text-text-primary.block:nth-of-type(1)".to_string(),
            submit_selector: None,
            message_selector: "div.hatch-chat-groupable-bubble.rounded-22:nth-of-type(1)"
                .to_string(),
            generating_indicator_selector: None,
        };
        apply_custom_selectors(&mut driver, &custom);
        assert_eq!(driver.input_selector, "textarea.text-text-primary.block");
        assert_eq!(
            driver.message_selector,
            "div.hatch-chat-groupable-bubble.rounded-22"
        );
        // Skipped optional steps keep the driver selector.
        assert_eq!(
            driver.submit_selector.as_deref(),
            Some("button[aria-label*=\"Send\" i]")
        );
    }
}
