use serde::{Deserialize, Serialize};

/// One unified group chat thread (DATABASE.md §3.3, `threads`).
/// Deserialisable as well as serialisable: the bridge `sync.snapshot`
/// (DESIGN.md §4.3) round-trips threads through the same type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub is_pinned: bool,
    pub created_at: i64,
    pub updated_at: i64,
    /// Latest message preview for the sidebar (filled by list_threads).
    #[serde(default)]
    pub preview: Option<String>,
    /// Inbound replies newer than threads.last_read_at.
    #[serde(default)]
    pub unread_count: i64,
}

/// One isolated AI worker account (DATABASE.md §3.2, `ai_accounts`).
#[derive(Debug, Clone, Serialize)]
pub struct Worker {
    pub id: String,
    pub alias: String,
    pub display_name: String,
    /// manual | auto | pending (migration 006).
    #[serde(default)]
    pub display_name_source: String,
    pub driver_id: String,
    pub partition_dir: String,
    pub network_mode: String,
    pub status: String,
    pub is_enabled: bool,
    pub last_used_at: Option<i64>,
    /// Selector health: unknown | ok | needs_calibration | login.
    #[serde(default)]
    pub health_status: String,
    #[serde(default)]
    pub health_detail: Option<String>,
    #[serde(default)]
    pub health_checked_at: Option<i64>,
}

/// One site driver preset (DATABASE.md §3.1, `site_drivers`).
#[derive(Debug, Clone, Serialize)]
pub struct SiteDriver {
    pub id: String,
    pub name: String,
    pub default_url: String,
    pub stability_ms: i64,
    pub is_builtin: bool,
}

/// A site driver with its full DOM selector set (DESIGN.md §3.3).
/// Used by the prompt injector and the completion observer.
#[derive(Debug, Clone, Serialize)]
pub struct SiteDriverDetail {
    pub id: String,
    pub name: String,
    pub default_url: String,
    pub input_selector: String,
    pub submit_selector: Option<String>,
    pub message_selector: String,
    pub generating_indicator_selector: Option<String>,
    pub stability_ms: i64,
    pub is_builtin: bool,
}

/// One chat message (DATABASE.md §3.3, `messages`).
/// `extracted_urls` is the parsed `extracted_urls_json` array.
/// Deserialisable as well as serialisable: the bridge `sync.snapshot`
/// and `chat.message` events (DESIGN.md §4.3) round-trip messages
/// through the same type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    pub direction: String,
    pub sender_alias: String,
    pub target_directive: Option<String>,
    pub content_text: String,
    pub extracted_urls: Vec<ExtractedUrl>,
    /// Image URLs relayed from the AI reply bubble (migration 004).
    #[serde(default)]
    pub images: Vec<String>,
    pub status: String,
    pub error_reason: Option<String>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
}

/// One extracted link (DATABASE.md §3.3, `extracted_urls_json` entries).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedUrl {
    pub url: String,
    pub domain: String,
}

/// One persistent FIFO queue row (DATABASE.md §3.3, `worker_queue`).
/// `alias` is filled by `list_queue` for display; it is not a column.
#[derive(Debug, Clone, Serialize)]
pub struct QueueItem {
    pub id: String,
    pub message_id: String,
    pub account_id: String,
    pub prompt_text: String,
    pub status: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub alias: Option<String>,
    /// Auto-retry attempts already used (0 or 1).
    #[serde(default)]
    pub attempt_count: i64,
}

/// One persisted injection diagnostic (migration 005, last 20/worker).
#[derive(Debug, Clone, Serialize)]
pub struct DispatchDiag {
    pub id: String,
    pub account_id: String,
    pub queue_id: String,
    pub input_found: bool,
    pub submit_action: String,
    pub composer_cleared: bool,
    pub detail: String,
    pub created_at: i64,
}
