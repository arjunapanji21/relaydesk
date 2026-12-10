# PRD.md — Product Requirements Document

**Ecosystem Name:** RelayDesk & RelayClient  
**Version:** 1.2.0  
**Document Status:** Final Specification  
**Deliverable Applications:**
1. **RelayDesk (Desktop Host Portal):** macOS (Apple Silicon & Intel), Windows 10/11, Linux (x64/arm64)  
2. **RelayClient (Mobile Remote Companion):** iOS 16.0+, Android 10+  

**Architecture Type:** Local-First Desktop Web-Relay Portal (`Electron` / `Tauri v2` + Chromium `WebContentsView` + Embedded `wireproxy` Sidecar + `SQLite` + `WebSocket/REST Bridge`) paired with a Thin Cross-Platform Mobile Companion (`React Native / Expo`)

---

## 1. Executive Summary & Architectural Premise

### 1.1 Two-Application Ecosystem Vision
The product consists of two dedicated applications working together as a unified personal AI orchestration system:

1. **RelayDesk (Desktop Host Application):**  
   Acts as the central portal and orchestration engine running on the user's computer. Instead of paying per-token API fees, RelayDesk connects directly to the **official web chat interfaces** of multiple AI providers (`muse.ai`, Claude, ChatGPT, Gemini, Perplexity, and custom web agents) inside isolated browser session partitions. It unifies all logged-in accounts into a single `@mention`-driven group chat, routes geo-restricted accounts through an embedded per-session `wireproxy` US tunnel without a system-wide VPN, includes a full-featured Built-in Fast Browser (`Direct`, `US Tunnel`, and `Smart Auto-Bypass`), persists state in local SQLite, and hosts a local Bridge Server for mobile pairing.
2. **RelayClient (Mobile Remote Companion Application):**  
   Acts as a lightweight remote control app for iOS and Android that connects to **RelayDesk** over local Wi-Fi (LAN) or a private Tailscale mesh network. From anywhere, users can type `@mention` prompts on their phone, dispatch tasks through RelayDesk to any connected AI provider, monitor live desktop worker statuses, and receive text responses and cloud links in real time without running heavy browser engines or VPN tunnels on the mobile device.

### 1.2 Core Premise: 100% Cloud Execution & Text-Only Portal
RelayDesk and RelayClient perform **zero local AI inference, zero local image generation, and zero local video rendering**. All heavy computation—including multi-minute video synthesis, reasoning workflows, and direct cloud uploads (such as instructing an AI agent to upload generated videos to Google Drive or YouTube)—executes entirely on the upstream AI providers' cloud servers.

Accordingly, **RelayDesk operates strictly as a lightweight, text-only portal**:
* **Outbound Payload:** Plain-text prompts injected into official web AI chat inputs via `@mention` routing.
* **Inbound Payload:** Text-only replies, status confirmations, and external cloud hyperlinks (`drive.google.com`, `youtube.com`, etc.) extracted from the DOM.
* **Ultra-Low Tunnel Bandwidth Consumption:** Because heavy media previews (`.mp4`, `.webm`, `.m3u8`) are blocked from auto-buffering inside tunneled worker sessions, tunnel data usage remains at kilobytes per interaction, allowing even capped free WireGuard plans (such as 10 GB/month) to last all month.

### 1.3 Problem Statement
1. **Fragmented Multi-Account & Multi-Agent Workflows:** Managing multiple web AI accounts across separate browser windows or profiles forces constant tab switching and manual copy-pasting between models.
2. **All-or-Nothing OS VPN Bottlenecks:** Geo-locked AI features (such as US-only video agents) and ISP-blocked websites require a US exit IP, yet running an OS-wide VPN throttles local ISP download speeds and risks IP leaks if the connection drops.
3. **Mobile OS Background Suspension:** Mobile operating systems aggressively freeze background WebViews within seconds of locking the screen, breaking multi-minute cloud video generation tasks if initiated directly inside a mobile browser.
4. **Commercial VPN Licensing Restrictions:** Distributing software with hardcoded vendor VPN credentials violates third-party Terms of Service and triggers account bans.

### 1.4 Success Metrics (KPIs)
* **Text-Only Tunnel Efficiency:** Under 500 KB of tunnel bandwidth consumed per prompt-response cycle by blocking in-chat media auto-buffering.
* **Zero OS-Level VPN Dependency:** 100% of US-locked AI sessions and bypass browser tabs operate over per-partition SOCKS5 loopback tunnels without altering host OS network settings.
* **Uninterrupted Mobile-to-Desktop Delegation:** 100% task completion rate when a user sends a multi-minute prompt from `RelayClient` and immediately locks their phone screen.
* **End-to-End Dispatch Latency:** Under 300 ms from submitting an `@mention` message in `RelayDesk` (or receiving a WebSocket command from `RelayClient`) to injecting the plain-text prompt into the target background worker.

---

## 2. Target Users & Use Cases

### 2.1 Primary Persona: Solo AI Creator & Power User
* **Setup:** Runs `RelayDesk` on macOS/Windows/Linux (with optional Tailscale networking) and installs `RelayClient` on iOS or Android.
* **Workflow:** Drafts video concepts via `@claude_1` (`Direct` ISP route), delegates region-locked video rendering and Google Drive upload to `@muse_us1` (`US Tunnel` route) from either desktop or mobile, and opens the returned Drive URL in a `Direct` browser tab at full local ISP speed.

### 2.2 Secondary Persona: Commercial BYOK Ecosystem Customer
* **Setup:** Purchases a standalone software license for `RelayDesk` + `RelayClient` and imports their own WireGuard `.conf` file or SOCKS5 credentials (Bring-Your-Own-Key/Config).
* **Workflow:** Uses the two-app system out of the box as a multi-agent web orchestrator and split-tunnel browser with zero vendor-shared VPN accounts.

---

## 3. Functional Requirements — RelayDesk (Desktop Host)

### 3.1 Unified Multi-Agent Group Chat Relay (`FR-CHAT`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-CHAT-01** | **Unified Group Chat Timeline** | P0 | Render a single chronological group chat feed combining user prompts and text-only responses from all connected AI accounts, clearly labeled with each account's `@alias` and provider badge. |
| **FR-CHAT-02** | **Targeted `@mention` Routing** | P0 | Parse `@<alias>` prefixes (e.g., `@muse_us1`, `@claude_1`, `@gpt_work`) with real-time `@` autocomplete, strip the mention tag, and inject the plain-text prompt exclusively into the matching worker's official web chat input. |
| **FR-CHAT-03** | **Smart Group Directives** | P1 | Support `@auto` (routes to the least-recently-used idle worker within an assigned group) and `@all` (dispatches the prompt across all enabled workers simultaneously for side-by-side text comparison). |
| **FR-CHAT-04** | **Per-Worker Sequential Queue** | P0 | Enforce a strict concurrency limit of 1 active request per account (`busy` lock). Additional prompts targeting a busy account queue automatically in FIFO order and execute sequentially. |
| **FR-CHAT-05** | **Thread Affinity (Hot Page Reuse)** | P0 | Keep each worker's active web session alive in the background so follow-up prompts inside the same RelayDesk conversation continue within the existing AI chat thread. |
| **FR-CHAT-06** | **Smart Link Extraction & Direct Offloading** | P1 | Detect external URLs (`drive.google.com`, `youtube.com`, etc.) inside text replies, display structured link cards in the chat stream, and open clicked links in a `Direct` Built-in Browser tab at full local ISP speed. |

---

### 3.2 Multi-Account Session Isolation & Site Driver Engine (`FR-AGENT`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-AGENT-01** | **Partitioned Storage Isolation** | P0 | Isolate every AI account inside its own Electron `session.fromPartition('persist:agent_<id>')` with separate cookies, `localStorage`, `IndexedDB`, and HTTP cache, enabling simultaneous logins to multiple accounts on the same provider. |
| **FR-AGENT-02** | **Slide-Over Interactive Account Drawer** | P0 | Provide a one-click "Open Account View" drawer on Desktop displaying the live `WebContentsView` of any account so users can log in natively, solve CAPTCHAs/2FA, or inspect raw provider state. |
| **FR-AGENT-03** | **Modular Site Driver Catalog** | P0 | Ship built-in DOM adapter presets for `muse.ai`, `ChatGPT`, `Claude`, `Google Gemini`, `Perplexity`, and a `Universal Heuristic` fallback adapter for any web-based AI chat interface. |
| **FR-AGENT-04** | **Visual Element Picker** | P1 | Include an interactive DOM calibration tool inside the Account Drawer allowing users to click the chat input box, submit button, streaming indicator, and assistant message container to record custom CSS selectors without editing code. |
| **FR-AGENT-05** | **Hybrid Completion & Text Extraction** | P0 | Detect generation completion by monitoring the disappearance of the provider's streaming/stop button paired with a configurable DOM text-stability debounce timer (`2,500 ms` default), then extract clean plain text and anchor `href` links. |

---

### 3.3 Embedded Split-Tunnel Engine (`FR-NET`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-NET-01** | **Embedded `wireproxy` Sidecar** | P0 | Bundle `wireproxy` inside `RelayDesk` as a managed child process that converts standard WireGuard `.conf` files into local loopback SOCKS5 endpoints (`127.0.0.1:<port>`) without OS root privileges or global VPN interfaces. |
| **FR-NET-02** | **BYOK Tunnel Profile Manager** | P0 | Allow users to import multiple WireGuard `.conf` files or external SOCKS5/HTTP proxy URLs, assign friendly names (e.g., `US-East Windscribe`), and verify exit IP and country on demand. |
| **FR-NET-03** | **Per-Account & Per-Tab Network Routing** | P0 | Assign every AI worker and Built-in Browser tab independently to `Direct` (native ISP), `Tunnel` (locked SOCKS5 exit), or `Smart Auto-Bypass` (PAC domain routing). |
| **FR-NET-04** | **Fail-Closed Kill Switch** | P0 | Configure `Tunnel` partitions exclusively with `socks5://127.0.0.1:<port>` and zero `DIRECT` fallback. If `wireproxy` terminates or disconnects, tunneled requests fail closed immediately without leaking the host ISP IP. |
| **FR-NET-05** | **Pre-Flight Geo-Verification Guard** | P1 | Before dispatching prompts on a geo-locked worker (`require_us_exit = true`), verify that the active tunnel exit country matches `US`; halt dispatch and notify the user on mismatch. |

---

### 3.4 Anti-Leak Identity Lock & Media Quota Saver (`FR-GUARD`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-GUARD-01** | **Timezone, Locale & Geolocation Lock** | P0 | Apply Chrome DevTools Protocol `Emulation.setTimezoneOverride` (`America/New_York`), `en-US` locale headers, and US geolocation coordinates on `US Tunnel` partitions. |
| **FR-GUARD-02** | **WebRTC IP Leak Suppression** | P0 | Enforce `webrtcIPHandlingPolicy: 'disable_non_proxied_udp'` on all `Tunnel` and `Smart Auto-Bypass` `WebContentsView` instances to prevent local IP disclosure over UDP. |
| **FR-GUARD-03** | **In-Chat Media Auto-Buffer Blocker** | P0 | Intercept and abort `media` resource requests and `.mp4`, `.webm`, and `.m3u8` streams via `session.webRequest.onBeforeRequest` on tunneled workers so embedded video previews never consume VPN bandwidth. |

---

### 3.5 Built-in Multi-Tab Fast Browser (`FR-BROWSE`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-BROWSE-01** | **Tabbed Browser Workspace** | P0 | Provide a full multi-tab web browser accessible directly from the `RelayDesk` sidebar alongside the Unified Relay Chat view. |
| **FR-BROWSE-02** | **Address-Bar Network Mode Switcher** | P0 | Display an interactive network mode pill in the address bar allowing each tab to switch instantaneously between `Direct` (100% local ISP speed), `US Tunnel` (bypass ISP blocks and regional restrictions without external VPN), and `Smart Auto-Bypass`. |
| **FR-BROWSE-03** | **One-Click Auto-Bypass Domain Rule** | P1 | Provide an address-bar action ("Route Domain via Tunnel") that adds the active tab's hostname to the Smart PAC bypass list and reloads the tab over the tunnel. |

---

### 3.6 Local Mobile Bridge Server (`FR-BRIDGE`)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-BRIDGE-01** | **Authenticated LAN / Tailscale Bridge** | P0 | Run a local HTTP + WebSocket server inside `RelayDesk` bound to LAN and/or private Tailscale interfaces (`100.x.y.z`), rejecting all unauthenticated connections. |
| **FR-BRIDGE-02** | **QR Code Device Pairing** | P0 | Generate a pairing QR code containing host endpoints and a single-use pairing secret that exchanges for a revocable 256-bit `deviceToken` stored in SQLite. |
| **FR-BRIDGE-03** | **Real-Time State Broadcast** | P0 | Push chat messages, queue acknowledgments, tunnel health changes, and worker status transitions (`idle`, `busy`, `login_required`, `tunnel_offline`) to all connected `RelayClient` instances over WebSocket. |

---

## 4. Functional Requirements — RelayClient (Mobile Remote Companion)

| ID | Requirement | Priority | Description |
| :--- | :--- | :--- | :--- |
| **FR-MOBILE-01** | **QR Code Host Onboarding** | P0 | Scan the QR code displayed in `RelayDesk` (or enter Host IP and pairing token manually) to pair the iOS/Android device and store credentials securely in iOS Keychain / Android Keystore. |
| **FR-MOBILE-02** | **Remote `@mention` Chat & Quick-Chips** | P0 | Render the synchronized group chat timeline with `@alias` autocomplete and one-tap quick-mention chips (`@auto`, `@muse_us1`, `@claude_1`) above the mobile keyboard to dispatch prompts to `RelayDesk`. |
| **FR-MOBILE-03** | **Live Desktop Worker Monitor** | P0 | Display real-time availability badges (`Ready`, `Busy`, `Queue Depth`, `Login Required`) for every AI worker configured on `RelayDesk`. |
| **FR-MOBILE-04** | **Background-Resilient Delegation** | P0 | Allow users to lock their phone or switch apps immediately after sending a prompt; `RelayDesk` completes the cloud wait on Desktop, stores the text reply in SQLite, and syncs the completed message to `RelayClient` upon reconnect. |
| **FR-MOBILE-05** | **Native Cloud Link Handoff** | P1 | Render extracted Google Drive, YouTube, and external links as tappable cards that open directly in the mobile OS browser or native cloud apps using the phone's own data/Wi-Fi connection. |
| **FR-MOBILE-06** | **Thin-Client Footprint** | P0 | Contain zero embedded browser engines and zero mobile WireGuard tunnels, ensuring minimal battery drain, storage footprint, and RAM usage on iOS and Android. |

---

## 5. Non-Functional Requirements

### 5.1 UI & UX Standards
* **Clean, Emoji-Free Interface:** Strictly use crisp typography, 1.5px stroke vector icons, and semantic color-coded status pills with zero emojis across both `RelayDesk` and `RelayClient`.
* **Light Mode & Dark Mode:** Full theme support synced with OS system settings by default, plus a manual theme toggle.
* **Skeleton Loading States:** Render structured animated skeleton placeholders during initial worker boot, account drawer loading, mobile initial sync, and active AI generation.
* **Keyboard-First Desktop Navigation:** `Cmd/Ctrl + 1` (Relay Chat), `Cmd/Ctrl + 2` (Built-in Browser), `Cmd/Ctrl + K` (Command Palette), `Cmd/Ctrl + T/W` (Browser Tabs), `Cmd/Ctrl + Shift + U` (Cycle Tab Network Mode), `Enter` (Send Prompt).

### 5.2 Security & Privacy
* **Local-First Persistence:** All threads, messages, account settings, site drivers, and PAC domain lists reside locally on the `RelayDesk` host in SQLite (`better-sqlite3` in WAL mode).
* **Encryption at Rest:** WireGuard private keys, SOCKS5 credentials, and mobile pairing secrets are encrypted using **AES-256-GCM** backed by OS keychain storage (`safeStorage` on Desktop; Keychain/Keystore on Mobile).
* **Renderer Hardening:** Desktop UI windows enforce `contextIsolation: true`, `nodeIntegration: false`, and strict typed IPC validation.

### 5.3 Performance & Resource Constraints
* **Cold Startup Time:** `RelayDesk` shell and SQLite state load in under 2.5 seconds.
* **Worker Memory Management:** Inactive background `WebContentsView` instances use Chromium background timer throttling, and users can toggle `Sleep / Wake` per worker from the sidebar to free RAM while keeping session cookies intact on disk.

### 5.4 Licensing & Commercial Readiness
* **Permissive Open-Source Stack:** Built exclusively on commercial-friendly open-source dependencies (`Electron`/`Tauri`, `React`, `wireproxy`, `SQLite`).
* **Strict BYOK Model:** Zero bundled third-party VPN credentials or vendor accounts, ensuring full compliance with third-party VPN Terms of Service for commercial software sales.

---

## 6. Out of Scope (Version 1.0)
* Cloud-hosted SaaS relay servers or multi-tenant cloud accounts.
* Local video rendering, transcoding, or media file storage inside `RelayDesk` or `RelayClient`.
* Standalone mobile execution without an active `RelayDesk` desktop host.
