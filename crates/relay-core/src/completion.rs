//! Hybrid completion detection and URL extraction (DESIGN.md §3.4).
//!
//! Two phases, from the spec:
//! * Phase A — the provider's streaming/stop indicator is present while
//!   generation runs; completion starts when it disappears.
//! * Phase B — text-stability debounce: the latest assistant message text
//!   and its anchor `href`s must stay unchanged for `stability_ms`
//!   (default 2,500 ms, per-driver `stability_ms` from the site driver).
//!
//! `CompletionTracker` is pure state over timestamped observations, so the
//! timing rules are unit-testable without a webview. The observer script
//! built in `worker.rs` feeds it one observation per 500 ms poll.
//!
//! URL extraction is text-only: plain-text `https://` URLs in a reply and
//! `a[href]` values from the DOM are collected with their domains
//! (DATABASE.md §3.3, `extracted_urls_json`).

/// One poll observation from the worker webview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// True while the provider's streaming/stop indicator is in the DOM.
    pub generating: bool,
    /// `innerText` of the latest assistant message element.
    pub text: String,
    /// `href` attributes of anchors inside that element.
    pub hrefs: Vec<String>,
    /// Image sources inside that element (AI-generated pictures).
    pub images: Vec<String>,
}

use crate::types::ExtractedUrl;

/// Hybrid completion tracker. Feed it observations in time order;
/// `observe` returns `true` the moment completion is detected.
#[derive(Debug, Clone)]
pub struct CompletionTracker {
    stability_ms: i64,
    last_text: Option<String>,
    last_hrefs: Vec<String>,
    last_images: Vec<String>,
    stable_since_ms: Option<i64>,
    completed: bool,
}

impl CompletionTracker {
    /// `stability_ms` comes from the site driver (`stability_ms` column);
    /// the spec default is 2,500 ms (DESIGN.md §3.4).
    pub fn new(stability_ms: i64) -> Self {
        Self {
            stability_ms,
            last_text: None,
            last_hrefs: Vec::new(),
            last_images: Vec::new(),
            stable_since_ms: None,
            completed: false,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.completed
    }

    /// Feed one poll observation taken at `now_ms` (epoch ms).
    /// Returns true exactly when this observation completes the reply.
    pub fn observe(&mut self, obs: &Observation, now_ms: i64) -> bool {
        if self.completed {
            return true;
        }
        // Phase A: while the streaming indicator is present, the reply is
        // still generating — stability cannot start.
        if obs.generating {
            self.stable_since_ms = None;
            self.last_text = Some(obs.text.clone());
            self.last_hrefs = obs.hrefs.clone();
            self.last_images = obs.images.clone();
            return false;
        }
        // Empty text never completes. A driver whose message selector
        // matches nothing on the provider page would otherwise report
        // empty-but-stable text and finish the job with an empty reply
        // (first real-device test, 2026-12-14). The host's reply
        // timeout fails such a job honestly instead.
        // An image-only reply (picture, no caption) still completes:
        // empty text blocks completion only when there are no images.
        if obs.text.trim().is_empty() && obs.images.is_empty() {
            self.stable_since_ms = None;
            self.last_text = Some(obs.text.clone());
            self.last_hrefs = obs.hrefs.clone();
            self.last_images = obs.images.clone();
            return false;
        }
        let changed = self.last_text.as_deref() != Some(obs.text.as_str())
            || self.last_hrefs != obs.hrefs
            || self.last_images != obs.images;
        if changed {
            // Phase B restarts: text, links, or images moved.
            self.last_text = Some(obs.text.clone());
            self.last_hrefs = obs.hrefs.clone();
            self.last_images = obs.images.clone();
            self.stable_since_ms = Some(now_ms);
            return false;
        }
        let since = match self.stable_since_ms {
            Some(s) => s,
            None => {
                self.stable_since_ms = Some(now_ms);
                return false;
            }
        };
        if now_ms - since >= self.stability_ms {
            self.completed = true;
            return true;
        }
        false
    }
}

/// Domain of a URL: host without scheme, path, query, or leading `www.`.
/// Returns `None` for non-HTTP(S) values.
pub fn url_domain(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches([':', ' ']);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some(host.to_string())
}

/// Extract `https://` / `http://` URLs out of plain reply text, in order,
/// deduplicated. Trailing punctuation and closing brackets are trimmed —
/// they are sentence punctuation, not part of the URL.
pub fn extract_urls_from_text(text: &str) -> Vec<ExtractedUrl> {
    let mut out: Vec<ExtractedUrl> = Vec::new();
    for token in text.split_whitespace() {
        let start = token.find("https://").or_else(|| token.find("http://"));
        let Some(start) = start else { continue };
        let mut url = &token[start..];
        url = url.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'']);
        let Some(domain) = url_domain(url) else { continue };
        let url = url.to_string();
        if !out.iter().any(|u| u.url == url) {
            out.push(ExtractedUrl { url, domain });
        }
    }
    out
}

/// Extract links from the DOM `href` values the observer collected.
pub fn extract_urls_from_hrefs(hrefs: &[String]) -> Vec<ExtractedUrl> {
    let mut out: Vec<ExtractedUrl> = Vec::new();
    for href in hrefs {
        let href = href.trim();
        let Some(domain) = url_domain(href) else { continue };
        let url = href.to_string();
        if !out.iter().any(|u| u.url == url) {
            out.push(ExtractedUrl { url, domain });
        }
    }
    out
}

/// Merge text URLs and href URLs, text first, deduplicated by URL.
pub fn merge_extracted_urls(text: &str, hrefs: &[String]) -> Vec<ExtractedUrl> {
    let mut out = extract_urls_from_text(text);
    for u in extract_urls_from_hrefs(hrefs) {
        if !out.iter().any(|x| x.url == u.url) {
            out.push(u);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(generating: bool, text: &str) -> Observation {
        Observation {
            generating,
            text: text.to_string(),
            hrefs: vec![],
            images: vec![],
        }
    }

    #[test]
    fn image_only_reply_completes() {
        let mut t = CompletionTracker::new(2500);
        let img = Observation {
            generating: false,
            text: String::new(),
            hrefs: vec![],
            images: vec!["https://example.com/cat.png".to_string()],
        };
        assert!(!t.observe(&img, 1000));
        assert!(t.observe(&img, 3500), "stable image, empty text completes");
    }

    #[test]
    fn completes_after_stability_window() {
        let mut t = CompletionTracker::new(2500);
        assert!(!t.observe(&obs(false, "hello"), 1000));
        assert!(!t.observe(&obs(false, "hello"), 2000));
        assert!(!t.observe(&obs(false, "hello"), 3499));
        assert!(t.observe(&obs(false, "hello"), 3500));
        assert!(t.is_complete());
    }

    #[test]
    fn empty_text_never_completes() {
        // A message selector that matches nothing reports empty text
        // forever; that must not finish the job with an empty reply.
        let mut t = CompletionTracker::new(2500);
        assert!(!t.observe(&obs(false, ""), 1000));
        assert!(!t.observe(&obs(false, ""), 100000));
        assert!(!t.observe(&obs(false, "   "), 200000));
        assert!(!t.is_complete());
        // A real reply afterwards still completes normally.
        assert!(!t.observe(&obs(false, "halo"), 201000));
        assert!(t.observe(&obs(false, "halo"), 203500));
    }

    #[test]
    fn generating_indicator_blocks_completion() {
        let mut t = CompletionTracker::new(2500);
        assert!(!t.observe(&obs(true, "hello"), 1000));
        assert!(!t.observe(&obs(true, "hello"), 10000));
        assert!(!t.is_complete());
        // Indicator disappears at 11000; stability runs from then.
        assert!(!t.observe(&obs(false, "hello"), 11000));
        assert!(!t.observe(&obs(false, "hello"), 13000));
        assert!(t.observe(&obs(false, "hello"), 13500));
    }

    #[test]
    fn text_change_restarts_the_debounce() {
        let mut t = CompletionTracker::new(2500);
        assert!(!t.observe(&obs(false, "hello"), 1000));
        assert!(!t.observe(&obs(false, "hello world"), 3000));
        // Stability now runs from 3000, not 1000.
        assert!(!t.observe(&obs(false, "hello world"), 5000));
        assert!(t.observe(&obs(false, "hello world"), 5500));
    }

    #[test]
    fn href_change_restarts_the_debounce() {
        let mut t = CompletionTracker::new(1000);
        let mut o = obs(false, "see link");
        o.hrefs = vec!["https://drive.google.com/a".to_string()];
        assert!(!t.observe(&o, 1000));
        o.hrefs.push("https://youtube.com/b".to_string());
        assert!(!t.observe(&o, 1500));
        assert!(t.observe(&o, 2500));
    }

    #[test]
    fn respects_per_driver_stability_ms() {
        // chatgpt driver: 2000 ms (DATABASE.md seed).
        let mut t = CompletionTracker::new(2000);
        assert!(!t.observe(&obs(false, "x"), 0));
        assert!(t.observe(&obs(false, "x"), 2000));
    }

    #[test]
    fn extracts_plain_text_urls_with_domains() {
        let urls = extract_urls_from_text(
            "Done: https://drive.google.com/file/d/abc and https://www.youtube.com/watch?v=1.",
        );
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].url, "https://drive.google.com/file/d/abc");
        assert_eq!(urls[0].domain, "drive.google.com");
        assert_eq!(urls[1].domain, "youtube.com");
    }

    #[test]
    fn trims_trailing_punctuation_and_dedupes() {
        let urls = extract_urls_from_text(
            "(see https://example.com/a), also https://example.com/a!",
        );
        assert_eq!(urls.len(), 1);
        assert_eq!(urls[0].url, "https://example.com/a");
    }

    #[test]
    fn ignores_non_urls_and_bare_domains() {
        assert!(extract_urls_from_text("visit drive.google.com soon").is_empty());
        assert!(extract_urls_from_text("no links here").is_empty());
    }

    #[test]
    fn href_extraction_skips_non_http() {
        let urls = extract_urls_from_hrefs(&[
            "https://drive.google.com/x".to_string(),
            "javascript:void(0)".to_string(),
            "#anchor".to_string(),
        ]);
        assert_eq!(urls.len(), 1);
        assert_eq!(urls[0].domain, "drive.google.com");
    }

    #[test]
    fn merge_prefers_text_order_and_dedupes() {
        let merged = merge_extracted_urls(
            "https://a.example.com/1",
            &["https://a.example.com/1".to_string(), "https://b.example.com/2".to_string()],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].url, "https://a.example.com/1");
        assert_eq!(merged[1].url, "https://b.example.com/2");
    }
}
