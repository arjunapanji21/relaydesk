# FLOWCHART.md — System Workflows & Sequence Diagrams

**Ecosystem Name:** RelayDesk & RelayClient  
**Version:** 1.3.0 (Tauri v2 Unified Stack)  
**Document Status:** Final Specification  
**Diagram Standard:** Mermaid v10+ Flowcharts & Sequence Diagrams paired with Deterministic Step Specifications  

---

## 1. End-to-End Ecosystem Topology & Data Flow

This flow illustrates how user commands originate from either the **RelayDesk** Desktop UI or the **RelayClient** mobile companion, pass through the Rust orchestration core, and reach upstream AI providers over isolated `Direct` or `US Tunnel` partitions without executing any local AI rendering.

```mermaid
flowchart TD
    subgraph Mobile["RelayClient (Tauri v2 iOS / Android)"]
        M_UI["Mobile Group Chat UI"]
        M_WS["Reconnecting WebSocket Client"]
        M_OS["OS Browser / Native App (tauri-plugin-opener)"]
    end

    subgraph Desktop["RelayDesk (Tauri v2 Desktop Host)"]
        D_UI["Desktop React UI (Chat & Built-in Browser)"]
        D_AXUM["Axum HTTP / WebSocket Bridge (LAN & Tailscale)"]
        D_ROUTER["Rust @mention Router & FIFO Worker Queues"]
        D_DB[("SQLite (relaydesk.db - WAL)")]
        D_SMART["Rust HTTP CONNECT Smart Router (127.0.0.1:smart_port)"]
        D_WP["Embedded wireproxy Sidecar (127.0.0.1:wg_port)"]

        subgraph Partitions["Isolated Tauri Webview Partitions"]
            W_DIRECT["Worker Webview: Direct Mode (e.g., @claude_1)"]
            W_TUNNEL["Worker Webview: Tunnel Mode + Media Blocker (e.g., @muse_us1)"]
            B_TAB["Built-in Browser Tab (Direct / US / Smart)"]
        end
    end

    subgraph Cloud["Upstream Cloud Services"]
        AI_US["US-Locked AI Provider (e.g., muse.ai)"]
        AI_GLOBAL["Global AI Provider (e.g., Claude / ChatGPT)"]
        GDRIVE["Google Drive / YouTube Cloud Storage"]
    end

    M_UI --> M_WS
    M_WS <-->|"ws://LAN or Tailscale IP"| D_AXUM
    D_UI <-->|"Tauri IPC"| D_ROUTER
    D_AXUM <--> D_ROUTER
    D_ROUTER <--> D_DB

    D_ROUTER -->|"Direct Prompt"| W_DIRECT
    D_ROUTER -->|"US-Locked Prompt"| W_TUNNEL

    W_DIRECT -->|"Native ISP"| AI_GLOBAL
    W_TUNNEL -->|"SOCKS5 Loopback"| D_WP
    D_WP -->|"Encrypted WireGuard UDP"| AI_US

    B_TAB -->|"Smart Mode"| D_SMART
    D_SMART -->|"Matched Domain"| D_WP
    D_SMART -->|"Unmatched Domain"| GDRIVE

    AI_US -.->|"Cloud-to-Cloud Video Upload"| GDRIVE
    AI_US -->|"Text + Drive URL Only"| W_TUNNEL
    W_TUNNEL -->|"Extracted Text & Link"| D_ROUTER
    M_UI -->|"Tap Cloud Link"| M_OS
    M_OS -->|"Direct Mobile Data"| GDRIVE
```

### Key Architectural Takeaways
1. **Text-Only Loop:** Heavy media files (`.mp4`, `.webm`, `.m3u8`) never traverse the `wireproxy` tunnel back to `RelayDesk`; upstream agents upload generated media directly to cloud storage (Google Drive or YouTube) and return plain-text confirmations with hyperlinks.
2. **Zero Mobile Webviews:** `RelayClient` communicates strictly over WebSocket JSON frames with `RelayDesk`'s Axum bridge, keeping mobile battery and RAM usage minimal.

---

## 2. Embedded `wireproxy` Startup & Fail-Closed Kill Switch Flow

This workflow governs how `RelayDesk` decrypts a BYOK WireGuard `.conf` profile, launches the `wireproxy` sidecar, verifies the exit country (`US`), and enforces a fail-closed Kill Switch if the tunnel disconnects.

```mermaid
flowchart TD
    START([User Activates Tunnel Profile]) --> FETCH_KEY["Retrieve Master Key from OS Keychain (keyring)"]
    FETCH_KEY --> DECRYPT["Decrypt encrypted_config_blob via AES-256-GCM in Memory"]
    DECRYPT --> TEMP_CONF["Write Ephemeral .conf (chmod 0600) + Append Socks5 BindAddress"]
    TEMP_CONF --> SPAWN["Spawn wireproxy Sidecar via tauri-plugin-shell"]
    SPAWN --> DELETE_CONF["Delete Ephemeral .conf File Immediately"]
    DELETE_CONF --> PROBE_SOCKS{"SOCKS5 Handshake on 127.0.0.1:wg_port OK?"}

    PROBE_SOCKS -- "No (Timeout / Error)" --> MARK_ERR["Set Tunnel Status = 'error' & Kill Child Process"]
    PROBE_SOCKS -- "Yes" --> CHECK_GEO["Query https://ipinfo.io/country via SOCKS5 Socket"]
    CHECK_GEO --> GEO_MATCH{"Exit Country == expected_country (US)?"}

    GEO_MATCH -- "No" --> GEO_WARN["Alert User: Exit Country Mismatch & Halt Geo-Locked Workers"]
    GEO_MATCH -- "Yes" --> CONNECTED["Update SQLite Status = 'connected' & Broadcast tunnel.status"]

    CONNECTED --> MONITOR{"Monitor wireproxy Process & Health Heartbeat"}
    MONITOR -- "Healthy" --> MONITOR
    MONITOR -- "Process Terminated / Stall" --> KILL_SWITCH["Fail-Closed Kill Switch Triggered"]
    KILL_SWITCH --> BLOCK_TRAFFIC["Webviews Reject Outbound Packets (No DIRECT Fallback)"]
    BLOCK_TRAFFIC --> PAUSE_WORKERS["Set Dependent Workers = 'tunnel_offline' & Alert UI/Mobile"]
```

### Step-by-Step Execution Rules
1. **Ephemeral Secret Handling:** The decrypted WireGuard private key exists on disk for only milliseconds inside a `0600`-permissioned temporary file and is unlinked immediately after `wireproxy` binds its local loopback port.
2. **Pre-Flight Geo Guard:** Before marking a tunnel ready, Rust confirms the exit IP resolves to `US`. If a user accidentally imports a non-US WireGuard configuration, geo-locked workers refuse to dispatch prompts.
3. **Fail-Closed Guarantee:** Because `WebviewBuilder::proxy_url` is configured strictly with `socks5://127.0.0.1:[wg_port]` and zero `DIRECT` fallback, any unexpected termination of `wireproxy` immediately halts network traffic in dependent partitions without leaking the host ISP IP address.

---

## 3. Unified `@mention` Routing & Sequential Worker Execution Flow

This sequence diagram details the lifecycle of a user prompt from submission (on Desktop or Mobile) through target resolution, sequential worker locking, DOM prompt injection, hybrid completion detection, and link extraction.

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant Client as RelayDesk UI / RelayClient
    participant Router as Rust @mention Router
    participant DB as SQLite (relaydesk.db)
    participant Worker as Worker Task Loop
    participant Webview as Isolated AI Webview
    participant Cloud as Upstream AI Provider

    User->>Client: Submit "@muse_us1 Create 30s drone reel & upload to Drive"
    Client->>Router: Dispatch prompt (clientMsgId, threadId, rawText)
    Router->>DB: Insert outbound_user message (status = 'queued')
    Router->>Router: Parse directive (@alias | @auto | @all)
    Router->>DB: Enqueue row in worker_queue (status = 'pending')
    Router-->>Client: Emit chat.ack (queued) & worker.status (busy)

    Worker->>DB: Pop oldest 'pending' job (FIFO, maxConcurrency = 1)
    Worker->>Worker: Run Pre-Flight Geo Guard (verify US exit if required)
    Worker->>Webview: webview.eval(injectPromptScript)
    Webview->>Cloud: Submit text into active web chat thread
    Cloud-->>Webview: Stream text response (media buffering aborted)

    loop Hybrid Completion Detection
        Webview->>Webview: Watch generatingIndicatorSelector disappear
        Webview->>Webview: Debounce innerText & a[href] stability (2500 ms)
    end

    Webview->>Worker: invoke('worker_report_result', { text, extractedUrls })
    Worker->>DB: Insert inbound_ai message & mark worker_queue = 'done'
    Worker->>DB: Update ai_accounts.status = 'idle' & last_used_at
    Worker-->>Client: Broadcast chat.message & worker.status (idle)
```

### Routing Directive Resolution Logic
* **`@[alias] [prompt]`:** Validates that `alias` exists and `is_enabled = 1`. Enqueues the stripped prompt onto that specific account's FIFO queue.
* **`@auto [prompt]`:** Queries `ai_accounts` where `is_enabled = 1` and `status = 'idle'`, ordered by `last_used_at ASC`, and dispatches to the least-recently-used worker. If all workers are `busy`, selects the worker with the shortest `worker_queue` depth.
* **`@all [prompt]`:** Creates separate `worker_queue` entries for every enabled worker simultaneously, allowing side-by-side comparison of responses from Claude, ChatGPT, Gemini, and `muse.ai` inside the same thread.

---

## 4. In-Chat Media Blocker & Direct Cloud Link Offloading Flow

To prevent capped WireGuard tunnels (such as 10 GB/month plans) from draining when AI providers embed `.mp4` or `.webm` preview players inside chat responses, `RelayDesk` separates metadata/text retrieval from media downloads.

```mermaid
flowchart TD
    RESP([AI Provider Returns Chat Response]) --> INTERCEPT["Initialization Script Intercepts DOM & Fetch Requests"]
    INTERCEPT --> CHECK_MEDIA{"Is Request Media Stream (.mp4 / .webm / .m3u8)?"}

    CHECK_MEDIA -- "Yes (block_heavy_media = 1)" --> ABORT["Abort Video Preload / Strip Media src Attribute"]
    ABORT --> SAVE_KB["Tunnel Bandwidth Used: Under 50 KB"]

    CHECK_MEDIA -- "No (Text / JSON / HTML)" --> PARSE_DOM["Extract Plain Text & Cloud Links (drive.google.com, youtube.com)"]
    PARSE_DOM --> RENDER_CARD["Render Text Reply + Clickable Cloud Link Card in Chat"]

    RENDER_CARD --> USER_CLICK{"User Clicks Cloud Link"}
    USER_CLICK -- "On RelayDesk (Desktop)" --> OPEN_DIRECT["Open URL in Built-in Browser (partitions/browser_direct)"]
    USER_CLICK -- "On RelayClient (Mobile)" --> OPEN_MOBILE["Open URL via tauri-plugin-opener (Safari / Chrome / Drive App)"]

    OPEN_DIRECT --> FULL_SPEED["Download / Stream Video at 100% Local ISP Speed (0 KB VPN Quota)"]
    OPEN_MOBILE --> FULL_SPEED_MOB["Download / Stream Video over Mobile Wi-Fi / Cellular (0 KB VPN Quota)"]
```

---

## 5. Built-in Multi-Tab Browser & Smart Auto-Bypass Flow

Each tab in `RelayDesk`'s Built-in Browser binds to one of three network modes (`Direct`, `US Tunnel`, or `Smart Auto-Bypass`) selectable from the address bar pill.

```mermaid
flowchart TD
    NAV([User Navigates to URL in Built-in Browser Tab]) --> MODE{"Check Active Tab Network Mode"}

    MODE -- "Direct Mode" --> P_DIRECT["Partition: partitions/browser_direct"]
    P_DIRECT --> ISP_OUT["Connect Directly via Local ISP (Maximum Speed)"]

    MODE -- "US Tunnel Mode" --> P_US["Partition: partitions/browser_us"]
    P_US --> GUARD_US["Apply US Timezone/Locale + Suppress WebRTC"]
    GUARD_US --> SOCKS_OUT["Route All Traffic via socks5://127.0.0.1:wg_port"]

    MODE -- "Smart Auto-Bypass Mode" --> P_SMART["Partition: partitions/browser_smart"]
    P_SMART --> RUST_PROXY["Rust HTTP CONNECT Proxy (127.0.0.1:smart_port)"]
    RUST_PROXY --> DOMAIN_CHECK{"Is Hostname in smart_bypass_domains?"}

    DOMAIN_CHECK -- "Yes (e.g., muse.ai, reddit.com)" --> TUNNEL_CHECK{"Is wireproxy Active?"}
    TUNNEL_CHECK -- "Yes" --> SOCKS_OUT
    TUNNEL_CHECK -- "No" --> FAIL_CLOSED["Reject Connection (Fail-Closed Kill Switch)"]

    DOMAIN_CHECK -- "No (General Web / Google Drive)" --> ISP_OUT

    ISP_OUT --> BLOCKED_CHECK{"Site Blocked by Local ISP?"}
    BLOCKED_CHECK -- "Yes" --> ONE_CLICK["User Clicks '+ Bypass Domain' in Address Bar"]
    ONE_CLICK --> INSERT_RULE["Insert Hostname into SQLite smart_bypass_domains & Reload Tab"]
    INSERT_RULE --> RUST_PROXY
    BLOCKED_CHECK -- "No" --> LOADED([Page Loaded])
```

---

## 6. QR Code Mobile Pairing & Background-Resilient Sync Flow

This flow covers device onboarding between `RelayDesk` (Desktop) and `RelayClient` (iOS/Android), as well as lock-screen resilient task delegation over LAN or Tailscale.

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant Desk as RelayDesk (Desktop Host)
    participant Mob as RelayClient (iOS / Android)
    participant Cloud as Upstream AI Provider

    Note over Desk,Mob: Phase 1: One-Time QR Code Pairing
    User->>Desk: Open Mobile Pairing Modal
    Desk->>Desk: Generate 32-char pairingCode (TTL 5 min) & Render QR
    User->>Mob: Scan QR Code via tauri-plugin-barcode-scanner
    Mob->>Desk: Parallel GET /api/health (LAN IP vs. Tailscale IP)
    Desk-->>Mob: 200 OK (Select lowest-latency reachable endpoint)
    Mob->>Desk: POST /api/pair/exchange { pairingCode, deviceName, platform }
    Desk->>Desk: Invalidate pairingCode & Store SHA-256(deviceToken) in SQLite
    Desk-->>Mob: Return 256-bit deviceToken (Saved in iOS Keychain / Android Keystore)

    Note over Desk,Mob: Phase 2: Background-Resilient Task Delegation
    Mob->>Desk: Connect WebSocket ws://[host]:47821/ws?token=[deviceToken]
    Desk-->>Mob: Emit sync.snapshot (threads, messages, worker statuses)
    User->>Mob: Send "@muse_us1 Render promo video & upload to Drive"
    Mob->>Desk: Emit chat.send
    User->>Mob: Locks Phone Screen (iOS / Android Suspends Mobile App)

    Desk->>Cloud: Inject Prompt via Background Worker Webview
    Cloud-->>Desk: Complete Generation & Return Google Drive URL (2 mins later)
    Desk->>Desk: Persist Reply in SQLite (messages) & Set Worker = 'idle'

    User->>Mob: Unlocks Phone & Opens RelayClient
    Mob->>Desk: Auto-Reconnect WebSocket
    Desk-->>Mob: Emit sync.snapshot with Completed Reply & Drive Link
    User->>Mob: Tap Drive Link -> Opens in Native Mobile Browser
```

---

## 7. Interactive Account Onboarding & Visual Element Picker Flow

When adding a new AI account or calibrating a custom web AI interface that differs from built-in presets, users use the Slide-Over Account Drawer without writing code.

```mermaid
flowchart TD
    ADD([User Clicks '+ Add Account' in RelayDesk]) --> CONFIG["Enter @alias, Select Site Driver, & Choose Network Mode (Direct / Tunnel)"]
    CONFIG --> CREATE_PART["Create Isolated Partition Directory (partitions/agent_id)"]
    CREATE_PART --> OPEN_DRAWER["Open Slide-Over Account Drawer with Live Child Webview"]
    OPEN_DRAWER --> USER_LOGIN["User Logs In Natively & Completes 2FA / CAPTCHA"]
    USER_LOGIN --> TEST_PROMPT{"Does Built-in Site Driver Detect Input & Reply?"}

    TEST_PROMPT -- "Yes" --> READY["Close Drawer -> Worker Status = 'idle' (Ready for @mention)"]
    TEST_PROMPT -- "No (Custom / Updated UI)" --> PICKER["Click 'Calibrate Selectors' (Visual Element Picker)"]

    PICKER --> STEP1["Step 1: Hover & Click Chat Input Box (inputSelector)"]
    STEP1 --> STEP2["Step 2: Hover & Click Send Button (submitSelector)"]
    STEP2 --> STEP3["Step 3: Hover & Click Stop Streaming Button (generatingIndicatorSelector)"]
    STEP3 --> STEP4["Step 4: Hover & Click Assistant Reply Container (messageSelector)"]
    STEP4 --> SAVE_DB["Save custom_selectors_json to SQLite ai_accounts"]
    SAVE_DB --> READY
```
