//! Dump the inject + observer scripts for one builtin driver preset as
//! JSON, so the Playwright fixture tests (qa/playwright-relay) run the
//! exact scripts the app evals in worker webviews — never a copy.
//!
//! Usage: cargo run --example dump_scripts -- <preset> <prompt>
//! Presets mirror the migrations/001_init.sql seeds (+003 for muse):
//! muse, chatgpt, claude, gemini, perplexity, universal — plus
//! `muse-calibrated`, the picker-calibrated selectors from Arjuna's
//! real muse.ai account view (2026-12-15, nth-of-type generalised
//! away, submit left to the heuristic fallback).

use relay_core::types::SiteDriverDetail;
use relay_core::worker::{inject_script, observer_script};

fn preset(id: &str) -> SiteDriverDetail {
    let (name, url, input, submit, message, generating, stability) = match id {
        "muse" => (
            "Muse AI",
            "https://muse.ai/",
            "textarea, [contenteditable=\"true\"]",
            Some("button[aria-label*=\"Send\" i], button[aria-label*=\"Kirim\" i]"),
            "[data-message-author=\"assistant\"], article",
            None,
            3000,
        ),
        "muse-calibrated" => (
            "Muse AI (calibrated)",
            "https://muse.ai/",
            "textarea.text-text-primary.block",
            None,
            "div.hatch-chat-groupable-bubble.rounded-22",
            None,
            3000,
        ),
        "chatgpt" => (
            "ChatGPT",
            "https://chatgpt.com/",
            "#prompt-textarea",
            Some("button[data-testid=\"send-button\"]"),
            "[data-message-author-role=\"assistant\"]",
            Some("button[data-testid=\"stop-button\"]"),
            2000,
        ),
        "claude" => (
            "Claude",
            "https://claude.ai/",
            "div[contenteditable=\"true\"]",
            Some("button[aria-label=\"Send message\"]"),
            ".font-claude-message, [data-is-streaming]",
            Some("button[aria-label=\"Stop response\"]"),
            2000,
        ),
        "gemini" => (
            "Google Gemini",
            "https://gemini.google.com/",
            ".ql-editor[contenteditable=\"true\"], rich-textarea [contenteditable=\"true\"]",
            Some("button.send-button"),
            "model-response, message-content",
            Some("button[aria-label*=\"Stop\"]"),
            2000,
        ),
        "perplexity" => (
            "Perplexity",
            "https://www.perplexity.ai/",
            "textarea[placeholder*=\"Ask\"]",
            Some("button[aria-label=\"Submit\"]"),
            ".prose",
            Some("button[aria-label=\"Stop generating\"]"),
            2000,
        ),
        _ => (
            "Universal Heuristic AI",
            "https://",
            "textarea, [contenteditable=\"true\"]",
            None,
            "[class*=\"message\"], [class*=\"response\"], article",
            None,
            2500,
        ),
    };
    SiteDriverDetail {
        id: id.to_string(),
        name: name.to_string(),
        default_url: url.to_string(),
        input_selector: input.to_string(),
        submit_selector: submit.map(|s| s.to_string()),
        message_selector: message.to_string(),
        generating_indicator_selector: generating.map(|s| s.to_string()),
        stability_ms: stability,
        is_builtin: true,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let preset_id = args.get(1).map(|s| s.as_str()).unwrap_or("muse");
    let prompt = args.get(2).map(|s| s.as_str()).unwrap_or("halo");
    let driver = preset(preset_id);
    let out = serde_json::json!({
        "inject": inject_script(&driver, prompt, "acc-fixture", "q-fixture"),
        "observer": observer_script(&driver, "acc-test", "q-test"),
    });
    println!("{out}");
}
