# DATABASE.md — Database Architecture & Schema Specification

**Ecosystem Name:** RelayDesk & RelayClient  
**Version:** 1.3.0 (Tauri v2 Unified Stack)  
**Document Status:** Final Specification  
**Database Engines:**
1. **RelayDesk (Desktop Host):** SQLite 3.45+ (Bundled via Rust `rusqlite` in WAL mode) + OS Keychain (`keyring`)  
2. **RelayClient (Mobile Companion):** Lightweight SQLite Local Cache (`tauri-plugin-sql`) + iOS Keychain / Android Keystore  

---

## 1. Persistence Architecture Overview

### 1.1 Single Source of Truth (`RelayDesk` Desktop Host)
Because `RelayDesk` acts as the stateful orchestration portal and bridge server for the entire ecosystem, its local SQLite database (`relaydesk.db`, stored inside `app_data_dir`) is the **single authoritative source of truth** for:
* Multi-account AI worker profiles, partition paths, and custom CSS selectors.
* Modular Site Driver definitions (`muse.ai`, ChatGPT, Claude, Gemini, Perplexity, Universal).
* Unified group chat threads, text-only messages, extracted cloud links, and persistent FIFO worker queues.
* Encrypted BYOK WireGuard `.conf` / SOCKS5 tunnel profiles and Smart Auto-Bypass domain lists.
* Paired `RelayClient` mobile device hashes and single-use QR pairing nonces.

### 1.2 Thin Client Cache (`RelayClient` Mobile App)
`RelayClient` maintains a lightweight read-through cache (`relayclient_cache.db`) on iOS and Android so users can inspect recent chat history and cloud links even when temporarily disconnected from the desktop host. All mutations (`chat.send`) execute against `RelayDesk` over WebSocket and synchronize back via `sync.snapshot` and `chat.message` events.

### 1.3 SQLite Runtime Configuration (`PRAGMA`)
Every connection opened by `RelayDesk`'s Rust backend initializes the following pragmas to guarantee high concurrency between background workers, the Axum mobile bridge, and the React UI:

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA temp_store = MEMORY;
```

---

## 2. Entity-Relationship Overview (`relaydesk.db`)

| Table Name | Primary Key | Foreign Keys | Role & Cardinality |
| :--- | :--- | :--- | :--- |
| `app_settings` | `key` (`TEXT`) | None | Global key-value configuration (theme, bridge port, default modes). |
| `tunnel_profiles` | `id` (`TEXT` UUID) | None | Stores BYOK WireGuard/SOCKS5 configurations (1-to-Many with `ai_accounts`, `smart_bypass_domains`, `browser_tabs`). |
| `site_drivers` | `id` (`TEXT` slug) | None | Built-in and custom DOM adapter presets (1-to-Many with `ai_accounts`). |
| `ai_accounts` | `id` (`TEXT` UUID) | `driver_id`, `tunnel_profile_id` | Isolated web AI worker sessions (`@alias`), network modes, and anti-leak flags. |
| `threads` | `id` (`TEXT` UUID) | None | Unified group chat conversations (1-to-Many with `messages`). |
| `messages` | `id` (`TEXT` UUID) | `thread_id`, `source_device_id` | Chronological user prompts, AI text replies, and extracted cloud URLs. |
| `worker_queue` | `id` (`TEXT` UUID) | `message_id`, `account_id` | Persistent sequential FIFO queue ensuring `maxConcurrency = 1` per account. |
| `smart_bypass_domains` | `id` (`TEXT` UUID) | `tunnel_profile_id` | Hostname rules routed through the Rust HTTP `CONNECT` proxy to `wireproxy`. |
| `browser_tabs` | `id` (`TEXT` UUID) | `tunnel_profile_id` | Persisted tabs and network modes (`direct` / `us` / `smart`) for the Built-in Browser. |
| `paired_devices` | `id` (`TEXT` UUID) | None | Authorized `RelayClient` mobile devices authenticated via SHA-256 Bearer tokens. |
| `pairing_nonces` | `code_hash` (`TEXT`) | None | Ephemeral single-use QR pairing codes with automatic expiration. |

---

## 3. Complete SQLite DDL Schema (`RelayDesk` Desktop Host)

### 3.1 Configuration, Tunnels, & Site Drivers

```sql
-- 1. Global Application Settings
CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 2. BYOK Tunnel Profiles (WireGuard .conf or External SOCKS5/HTTP)
CREATE TABLE IF NOT EXISTS tunnel_profiles (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,                          -- e.g., "US-East Windscribe"
    protocol TEXT NOT NULL CHECK (protocol IN ('wireguard', 'socks5', 'http')),
    encrypted_config_blob BLOB NOT NULL,         -- AES-256-GCM ciphertext of .conf or proxy URL
    encryption_nonce BLOB NOT NULL,              -- 12-byte unique GCM nonce
    local_socks_port INTEGER,                    -- Assigned loopback port (e.g., 25344)
    expected_country TEXT DEFAULT 'US',          -- ISO 3166-1 alpha-2 code for pre-flight guard
    last_verified_ip TEXT,
    last_verified_country TEXT,
    status TEXT NOT NULL DEFAULT 'disconnected'
        CHECK (status IN ('disconnected', 'connecting', 'connected', 'error')),
    bytes_tx INTEGER NOT NULL DEFAULT 0,
    bytes_rx INTEGER NOT NULL DEFAULT 0,
    is_default_us INTEGER NOT NULL DEFAULT 0,    -- 1 if used as default US Tunnel
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 3. Modular Site Drivers (DOM Selectors per AI Provider)
CREATE TABLE IF NOT EXISTS site_drivers (
    id TEXT PRIMARY KEY NOT NULL,                -- e.g., "muse", "chatgpt", "claude", "gemini"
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
```

### 3.2 Multi-Account AI Workers

```sql
-- 4. Isolated AI Worker Accounts
CREATE TABLE IF NOT EXISTS ai_accounts (
    id TEXT PRIMARY KEY NOT NULL,
    alias TEXT NOT NULL UNIQUE COLLATE NOCASE, -- Mention handle without '@', e.g., "muse_us1"
    display_name TEXT NOT NULL,
    driver_id TEXT NOT NULL REFERENCES site_drivers(id) ON UPDATE CASCADE ON DELETE RESTRICT,
    partition_dir TEXT NOT NULL UNIQUE,          -- e.g., "partitions/agent_a1b2c3"
    network_mode TEXT NOT NULL DEFAULT 'direct'
        CHECK (network_mode IN ('direct', 'tunnel')),
    tunnel_profile_id TEXT REFERENCES tunnel_profiles(id) ON DELETE SET NULL,
    require_us_exit INTEGER NOT NULL DEFAULT 0,  -- 1 = halt dispatch if exit country != 'US'
    block_heavy_media INTEGER NOT NULL DEFAULT 1,-- 1 = abort .mp4/.webm/.m3u8 auto-buffering
    timezone_id TEXT NOT NULL DEFAULT 'America/New_York',
    locale TEXT NOT NULL DEFAULT 'en-US',
    custom_selectors_json TEXT,                  -- Overrides from Visual Element Picker
    status TEXT NOT NULL DEFAULT 'sleeping'
        CHECK (status IN ('idle', 'busy', 'sleeping', 'login_required', 'tunnel_offline')),
    is_enabled INTEGER NOT NULL DEFAULT 1,
    auto_pool_group TEXT DEFAULT 'default',      -- Pool name targeted by @auto
    last_used_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
```

### 3.3 Unified Relay Chat & Sequential Worker Queue

```sql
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
    client_msg_id TEXT UNIQUE,                   -- Idempotency key from Desktop UI or RelayClient
    direction TEXT NOT NULL
        CHECK (direction IN ('outbound_user', 'inbound_ai', 'system_notice')),
    sender_alias TEXT NOT NULL,                  -- 'user' or worker alias (e.g., 'muse_us1')
    target_directive TEXT,                       -- Raw mention target (e.g., '@muse_us1', '@auto', '@all')
    content_text TEXT NOT NULL,                  -- Plain-text prompt or extracted AI reply
    extracted_urls_json TEXT NOT NULL DEFAULT '[]', -- JSON array: [{"url":"...","domain":"drive.google.com"}]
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
```

### 3.4 Built-in Fast Browser & Smart Auto-Bypass Router

```sql
-- 8. Smart Auto-Bypass Domain Rules (Used by Rust HTTP CONNECT Proxy)
CREATE TABLE IF NOT EXISTS smart_bypass_domains (
    id TEXT PRIMARY KEY NOT NULL,
    domain TEXT NOT NULL UNIQUE COLLATE NOCASE,-- e.g., "muse.ai", "reddit.com"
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
```

### 3.5 Mobile Bridge Authentication (`RelayClient`)

```sql
-- 10. Paired RelayClient Mobile Devices
CREATE TABLE IF NOT EXISTS paired_devices (
    id TEXT PRIMARY KEY NOT NULL,
    device_name TEXT NOT NULL,                   -- e.g., "iPhone 15 Pro", "Pixel 8"
    platform TEXT NOT NULL CHECK (platform IN ('ios', 'android')),
    token_hash TEXT NOT NULL UNIQUE,             -- Hex SHA-256 of 256-bit deviceToken
    last_ip TEXT,
    last_seen_at INTEGER,
    revoked_at INTEGER,                          -- NULL while active; timestamp when revoked
    created_at INTEGER NOT NULL
);

-- 11. Ephemeral Single-Use QR Pairing Nonces
CREATE TABLE IF NOT EXISTS pairing_nonces (
    code_hash TEXT PRIMARY KEY NOT NULL,         -- Hex SHA-256 of one-time QR pairingCode
    expires_at INTEGER NOT NULL,                 -- Unix epoch ms (TTL: 5 minutes)
    used_at INTEGER
);
```

---

## 4. Indexes & Initial Seed Data

### 4.1 Performance Indexes

```sql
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
```

### 4.2 Default Seed Data (`001_seed_defaults.sql`)

```sql
-- Built-in AI Site Drivers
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

-- Default Smart Auto-Bypass Domains
INSERT OR IGNORE INTO smart_bypass_domains (id, domain, include_subdomains, is_enabled, created_at) VALUES
('bypass-muse', 'muse.ai', 1, 1, unixepoch() * 1000),
('bypass-reddit', 'reddit.com', 1, 1, unixepoch() * 1000),
('bypass-vimeo', 'vimeo.com', 1, 1, unixepoch() * 1000);

-- Default General Thread & Settings
INSERT OR IGNORE INTO threads (id, title, is_pinned, created_at, updated_at) VALUES
('thread-general', 'General Multi-Agent Relay', 1, unixepoch() * 1000, unixepoch() * 1000);

INSERT OR IGNORE INTO app_settings (key, value, updated_at) VALUES
('bridge_port', '47821', unixepoch() * 1000),
('bridge_enabled', 'true', unixepoch() * 1000),
('theme_mode', 'system', unixepoch() * 1000),
('default_browser_mode', 'direct', unixepoch() * 1000);
```

---

## 5. Secrets Encryption & Keychain Binding (`AES-256-GCM`)

To maintain strict **BYOK security**, raw WireGuard private keys (`PrivateKey = ...`) and SOCKS5 passwords are never written in plaintext to `relaydesk.db`:

1. **Master Key Provisioning:** On first launch, `RelayDesk` generates a cryptographically random 256-bit master key (`OsRng`) and stores it inside the host operating system's secure credential vault via the Rust `keyring` crate (`macOS Keychain`, `Windows Credential Manager`, or `Linux Secret Service`).
2. **Encryption at Rest:** Before inserting or updating a row in `tunnel_profiles`, Rust encrypts the raw WireGuard `.conf` string or SOCKS5 URI using `aes_gcm::Aes256Gcm` with a fresh 96-bit random `encryption_nonce`, storing only `encrypted_config_blob` and `encryption_nonce` in SQLite.
3. **Ephemeral Runtime Materialization:** When `wireproxy` spawns, Rust decrypts the config strictly in memory, writes it to a temporary file with `0600` owner-only permissions, and deletes the temporary file immediately once `wireproxy` binds its local loopback socket.

---

## 6. `RelayClient` Mobile Local Storage Schema (`relayclient_cache.db`)

`RelayClient` (Tauri v2 iOS/Android) stores sensitive authentication tokens inside native OS secure storage (`iOS Keychain` / `Android Keystore`) and keeps a minimal 3-table SQLite cache for instant cold opens and offline reading:

```sql
-- 1. Paired Desktop Host Profiles (Token stored separately in OS Keychain by host_id)
CREATE TABLE IF NOT EXISTS paired_hosts (
    host_id TEXT PRIMARY KEY NOT NULL,
    host_name TEXT NOT NULL,
    lan_endpoint TEXT,                           -- e.g., "http://192.168.1.15:47821"
    tailscale_endpoint TEXT,                     -- e.g., "http://100.84.12.9:47821"
    is_active INTEGER NOT NULL DEFAULT 1,
    last_connected_at INTEGER
);

-- 2. Cached Thread List
CREATE TABLE IF NOT EXISTS cached_threads (
    id TEXT PRIMARY KEY NOT NULL,
    host_id TEXT NOT NULL REFERENCES paired_hosts(host_id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 3. Cached Text Messages & Extracted Cloud Links
CREATE TABLE IF NOT EXISTS cached_messages (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES cached_threads(id) ON DELETE CASCADE,
    client_msg_id TEXT UNIQUE,
    direction TEXT NOT NULL,
    sender_alias TEXT NOT NULL,
    content_text TEXT NOT NULL,
    extracted_urls_json TEXT NOT NULL DEFAULT '[]',
    sync_status TEXT NOT NULL DEFAULT 'synced'
        CHECK (sync_status IN ('pending_upload', 'synced', 'failed')),
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cached_messages_thread
    ON cached_messages(thread_id, created_at ASC);
```

---

## 7. Schema Migration & Backup Strategy

* **Embedded Forward-Only Migrations:** SQL migration files (`migrations/001_init.sql`, `migrations/002_*.sql`) are compiled directly into the Rust binary via `include_str!()` and tracked in a `schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER)` table during `tauri::Builder::setup`.
* **Crash Recovery on Startup:** On `RelayDesk` startup, Rust resets any orphaned `worker_queue` rows stuck in `'running'` back to `'pending'` and resets `ai_accounts.status` from `'busy'` to `'sleeping'` so interrupted sessions recover cleanly without deadlocks.
* **Database Export:** Users can export a consistent snapshot of `relaydesk.db` via SQLite's `VACUUM INTO` command from Settings (excluding encrypted tunnel blobs if sharing templates across machines).
