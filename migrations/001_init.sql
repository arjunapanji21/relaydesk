-- RelayDesk — 001_init.sql
-- Source: docs/DATABASE.md v1.3.0 §1.3 (PRAGMAs), §3 (DDL, 11 tables),
-- §4.1 (indexes) and §4.2 (seed data). Copied verbatim from the spec;
-- no tables, columns or seed rows invented.
-- Apply with: sqlite3 relaydesk.db < migrations/001_init.sql

PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA temp_store = MEMORY;

-- 1. Global Application Settings
CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 2. BYOK Tunnel Profiles (WireGuard .conf or External SOCKS5/HTTP)
CREATE TABLE IF NOT EXISTS tunnel_profiles (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    protocol TEXT NOT NULL CHECK (protocol IN ('wireguard', 'socks5', 'http')),
    encrypted_config_blob BLOB NOT NULL,
    encryption_nonce BLOB NOT NULL,
    local_socks_port INTEGER,
    expected_country TEXT DEFAULT 'US',
    last_verified_ip TEXT,
    last_verified_country TEXT,
    status TEXT NOT NULL DEFAULT 'disconnected'
        CHECK (status IN ('disconnected', 'connecting', 'connected', 'error')),
    bytes_tx INTEGER NOT NULL DEFAULT 0,
    bytes_rx INTEGER NOT NULL DEFAULT 0,
    is_default_us INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 3. Modular Site Drivers (DOM Selectors per AI Provider)
CREATE TABLE IF NOT EXISTS site_drivers (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    default_url TEXT NOT NULL,
    input_selector TEXT NOT NULL,
    submit_selector TEXT,
    message_selector TEXT NOT NULL,
    generating_indicator_selector TEXT,
    stability_ms INTEGER NOT NULL DEFAULT 2500,
    is_builtin INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 4. Isolated AI Worker Accounts
CREATE TABLE IF NOT EXISTS ai_accounts (
    id TEXT PRIMARY KEY NOT NULL,
    alias TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name TEXT NOT NULL,
    driver_id TEXT NOT NULL REFERENCES site_drivers(id) ON UPDATE CASCADE ON DELETE RESTRICT,
    partition_dir TEXT NOT NULL UNIQUE,
    network_mode TEXT NOT NULL DEFAULT 'direct'
        CHECK (network_mode IN ('direct', 'tunnel')),
    tunnel_profile_id TEXT REFERENCES tunnel_profiles(id) ON DELETE SET NULL,
    require_us_exit INTEGER NOT NULL DEFAULT 0,
    block_heavy_media INTEGER NOT NULL DEFAULT 1,
    timezone_id TEXT NOT NULL DEFAULT 'America/New_York',
    locale TEXT NOT NULL DEFAULT 'en-US',
    custom_selectors_json TEXT,
    status TEXT NOT NULL DEFAULT 'sleeping'
        CHECK (status IN ('idle', 'busy', 'sleeping', 'login_required', 'tunnel_offline')),
    is_enabled INTEGER NOT NULL DEFAULT 1,
    auto_pool_group TEXT DEFAULT 'default',
    last_used_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 5. Unified Group Chat Threads
CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    is_pinned INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 6. Text-Only Group Chat Messages
CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    client_msg_id TEXT UNIQUE,
    direction TEXT NOT NULL
        CHECK (direction IN ('outbound_user', 'inbound_ai', 'system_notice')),
    sender_alias TEXT NOT NULL,
    target_directive TEXT,
    content_text TEXT NOT NULL,
    extracted_urls_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'completed'
        CHECK (status IN ('queued', 'dispatched', 'completed', 'failed')),
    error_reason TEXT,
    source_device_id TEXT REFERENCES paired_devices(id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL,
    completed_at INTEGER
);

-- 7. Persistent Sequential FIFO Queue per Worker
CREATE TABLE IF NOT EXISTS worker_queue (
    id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES ai_accounts(id) ON DELETE CASCADE,
    prompt_text TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'running', 'done', 'cancelled')),
    created_at INTEGER NOT NULL,
    started_at INTEGER,
    finished_at INTEGER
);

-- 8. Smart Auto-Bypass Domain Rules (Used by Rust HTTP CONNECT Proxy)
CREATE TABLE IF NOT EXISTS smart_bypass_domains (
    id TEXT PRIMARY KEY NOT NULL,
    domain TEXT NOT NULL UNIQUE COLLATE NOCASE,
    include_subdomains INTEGER NOT NULL DEFAULT 1,
    tunnel_profile_id TEXT REFERENCES tunnel_profiles(id) ON DELETE SET NULL,
    is_enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);

-- 9. Built-in Multi-Tab Browser Session State
CREATE TABLE IF NOT EXISTS browser_tabs (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL DEFAULT 'New Tab',
    url TEXT NOT NULL DEFAULT 'https://www.google.com',
    network_mode TEXT NOT NULL DEFAULT 'direct'
        CHECK (network_mode IN ('direct', 'us', 'smart')),
    tunnel_profile_id TEXT REFERENCES tunnel_profiles(id) ON DELETE SET NULL,
    tab_order INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

-- 10. Paired RelayClient Mobile Devices
CREATE TABLE IF NOT EXISTS paired_devices (
    id TEXT PRIMARY KEY NOT NULL,
    device_name TEXT NOT NULL,
    platform TEXT NOT NULL CHECK (platform IN ('ios', 'android')),
    token_hash TEXT NOT NULL UNIQUE,
    last_ip TEXT,
    last_seen_at INTEGER,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
);

-- 11. Ephemeral Single-Use QR Pairing Nonces
CREATE TABLE IF NOT EXISTS pairing_nonces (
    code_hash TEXT PRIMARY KEY NOT NULL,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
);

-- 4.1 Performance Indexes
CREATE INDEX IF NOT EXISTS idx_messages_thread_created
    ON messages(thread_id, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_worker_queue_account_status
    ON worker_queue(account_id, status, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_ai_accounts_auto_pool
    ON ai_accounts(is_enabled, status, auto_pool_group, last_used_at ASC);

CREATE INDEX IF NOT EXISTS idx_smart_bypass_enabled
    ON smart_bypass_domains(is_enabled, domain);

CREATE INDEX IF NOT EXISTS idx_paired_devices_active
    ON paired_devices(token_hash) WHERE revoked_at IS NULL;

-- 4.2 Default Seed Data
INSERT OR IGNORE INTO site_drivers (
    id, name, default_url, input_selector, submit_selector,
    message_selector, generating_indicator_selector, stability_ms, is_builtin, created_at, updated_at
) VALUES
(
    'muse', 'Muse AI', 'https://muse.ai/',
    'textarea, [contenteditable="true"]', NULL,
    '[data-message-author="assistant"], article', NULL, 3000, 1, unixepoch() * 1000, unixepoch() * 1000
),
(
    'chatgpt', 'ChatGPT', 'https://chatgpt.com/',
    '#prompt-textarea', 'button[data-testid="send-button"]',
    '[data-message-author-role="assistant"]', 'button[data-testid="stop-button"]', 2000, 1, unixepoch() * 1000, unixepoch() * 1000
),
(
    'claude', 'Claude', 'https://claude.ai/',
    'div[contenteditable="true"]', 'button[aria-label="Send message"]',
    '.font-claude-message, [data-is-streaming]', 'button[aria-label="Stop response"]', 2000, 1, unixepoch() * 1000, unixepoch() * 1000
),
(
    'gemini', 'Google Gemini', 'https://gemini.google.com/',
    '.ql-editor[contenteditable="true"], rich-textarea [contenteditable="true"]', 'button.send-button',
    'model-response, message-content', 'button[aria-label*="Stop"]', 2000, 1, unixepoch() * 1000, unixepoch() * 1000
),
(
    'perplexity', 'Perplexity', 'https://www.perplexity.ai/',
    'textarea[placeholder*="Ask"]', 'button[aria-label="Submit"]',
    '.prose', 'button[aria-label="Stop generating"]', 2000, 1, unixepoch() * 1000, unixepoch() * 1000
),
(
    'universal', 'Universal Heuristic AI', 'https://',
    'textarea, [contenteditable="true"]', NULL,
    '[class*="message"], [class*="response"], article', NULL, 2500, 1, unixepoch() * 1000, unixepoch() * 1000
);

INSERT OR IGNORE INTO smart_bypass_domains (id, domain, include_subdomains, is_enabled, created_at) VALUES
('bypass-muse', 'muse.ai', 1, 1, unixepoch() * 1000),
('bypass-reddit', 'reddit.com', 1, 1, unixepoch() * 1000),
('bypass-vimeo', 'vimeo.com', 1, 1, unixepoch() * 1000);

INSERT OR IGNORE INTO threads (id, title, is_pinned, created_at, updated_at) VALUES
('thread-general', 'General Multi-Agent Relay', 1, unixepoch() * 1000, unixepoch() * 1000);

INSERT OR IGNORE INTO app_settings (key, value, updated_at) VALUES
('bridge_port', '47821', unixepoch() * 1000),
('bridge_enabled', 'true', unixepoch() * 1000),
('theme_mode', 'system', unixepoch() * 1000),
('default_browser_mode', 'direct', unixepoch() * 1000);
