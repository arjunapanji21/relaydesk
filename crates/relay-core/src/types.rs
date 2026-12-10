use serde::Serialize;

/// One unified group chat thread (DATABASE.md §3.3, `threads`).
#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub is_pinned: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One isolated AI worker account (DATABASE.md §3.2, `ai_accounts`).
#[derive(Debug, Clone, Serialize)]
pub struct Worker {
    pub id: String,
    pub alias: String,
    pub display_name: String,
    pub driver_id: String,
    pub network_mode: String,
    pub status: String,
    pub is_enabled: bool,
    pub last_used_at: Option<i64>,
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
