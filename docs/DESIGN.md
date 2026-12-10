# DESIGN.md — System Architecture & UI/UX Design Specification

**Ecosystem Name:** RelayDesk & RelayClient  
**Version:** 1.3.0 (Tauri v2 Unified Stack)  
**Document Status:** Final Specification  
**Covered Applications:**
1. **RelayDesk (Desktop Host Portal — Tauri v2):** macOS (14.0+ Apple Silicon & Intel), Windows 10/11, Linux (x64/arm64)  
2. **RelayClient (Mobile Remote Companion — Tauri v2 Mobile):** iOS 16.0+, Android 10+  

---

## 1. System Architecture & Tauri v2 Monorepo Topology

### 1.1 Two-Application Ecosystem Separation
The system divides execution between a stateful **Desktop Host (`RelayDesk`)** and a stateless **Mobile Thin Client (`RelayClient`)**, both built on **Tauri v2**:

1. **RelayDesk (Tauri v2 Desktop Host):**
   * Runs locally on macOS, Windows, or Linux with a Rust core backend (`tokio` async runtime) and React/TypeScript frontend.
   * Spawns isolated child `Webview` instances (`tauri::webview::WebviewBuilder`) connected directly to the official web chat interfaces of multiple AI providers (`muse.ai`, Claude, ChatGPT, Gemini, Perplexity, and custom web agents) alongside a Built-in Multi-Tab Fast Browser.
   * Manages embedded `wireproxy` sidecar binaries (`tauri-plugin-shell`) to expose local loopback SOCKS5 endpoints (`127.0.0.1:[port]`) for US-locked webviews without altering host OS network interfaces.
   * Persists all accounts, conversation threads, site drivers, bypass domains, and mobile device tokens in an embedded SQLite database (`rusqlite` in WAL mode).
   * Hosts an embedded **Axum HTTP + WebSocket Bridge Server** bound to LAN and/or private Tailscale interfaces so `RelayClient` can dispatch `@mention` prompts remotely.

2. **RelayClient (Tauri v2 Mobile Remote Companion):**
   * Built with **Tauri v2 Mobile** (`tauri ios` / `tauri android`), sharing TypeScript protocol contracts and UI components with `RelayDesk`.
   * Contains **zero embedded AI worker webviews** and **zero mobile WireGuard tunnels**, preventing mobile battery drain and iOS/Android background suspension issues.
   * Connects to `RelayDesk` over WebSocket (`ws://` over LAN or encrypted Tailscale mesh IP), renders the unified group chat stream, provides `@mention` autocomplete and quick-tap chips, monitors live desktop worker statuses, and hands off returned cloud links (`drive.google.com`, `youtube.com`) to native OS browsers/apps via `tauri-plugin-opener`.

### 1.2 Pure Cloud Execution & Text-Only Data Pipeline
Because 100% of AI reasoning, image synthesis, and multi-minute video rendering executes on the upstream AI providers' cloud servers, `RelayDesk` and `RelayClient` exchange **text-only payloads**:
* **Outbound:** Plain-text prompts injected into official web AI chat boxes via `@mention` routing.
* **Inbound:** Extracted plain-text replies, completion confirmations, and external cloud hyperlinks (`drive.google.com`, `youtube.com`, CDN links).
* **Bandwidth Efficiency:** Media auto-buffering (`.mp4`, `.webm`, `.m3u8`) is intercepted and aborted inside tunneled worker webviews so preview video players never consume capped WireGuard tunnel data.

### 1.3 `RelayDesk` Internal Subsystem Breakdown (Rust + Tauri v2)

| Subsystem / Layer | Technology Stack | Primary Responsibility |
| :--- | :--- | :--- |
| **Tauri Core & Command Router** | Rust (`tauri` v2 + `tokio`) | Controls window/webview lifecycle, Tauri IPC commands (`#[tauri::command]`), event emission, and OS keychain secrets (`keyring` + `aes-gcm`). |
| **Isolated Webview Pool** | `tauri::webview::WebviewBuilder` (`unstable` multi-webview) | Creates isolated webviews per AI account and per browser tab using `.data_directory()` and `.proxy_url()`, and executes DOM prompt injection/extraction via `.eval()`. |
| **Split-Tunnel Sidecar Manager** | `tauri-plugin-shell` (`externalBin: wireproxy`) | Spawns one loopback SOCKS5 child process per active WireGuard `.conf` profile, probes exit country health, and enforces fail-closed behavior. |
| **Smart Auto-Bypass Proxy Router** | Embedded Rust `tokio` HTTP `CONNECT` Proxy | Listens on `127.0.0.1:[smart_port]`; routes matched bypass domains to `wireproxy` (`US Tunnel`) and connects unmatched domains `DIRECT`. |
| **Identity & Media Guard** | `WebviewBuilder::initialization_script` | Injects pre-load JavaScript overrides for timezone (`America/New_York`), `en-US` locale, WebRTC suppression, and `.mp4`/`.webm`/`.m3u8` media blocking. |
| **Local Persistence Engine** | Rust `rusqlite` (bundled SQLite, WAL mode) | Stores threads, messages, account configs, site driver CSS selectors, Smart Bypass domains, and paired mobile tokens. |
| **Mobile Bridge Server** | Rust `axum` + `tokio-tungstenite` | Authenticates paired `RelayClient` devices via SHA-256 hashed Bearer tokens, broadcasts live state events, and ingests remote `@mention` commands. |
| **Desktop Frontend UI** | React 19 + TypeScript + TailwindCSS | Renders the Unified Relay Chat, Built-in Multi-Tab Browser chrome, Slide-Over Account Drawer, Visual Element Picker, and Settings modals. |

### 1.4 `RelayClient` Internal Subsystem Breakdown (Tauri v2 Mobile)

| Subsystem / Layer | Technology Stack | Primary Responsibility |
| :--- | :--- | :--- |
| **Mobile Webview Shell** | Tauri v2 Mobile (`WKWebView` / `Android WebView`) + React | Renders responsive iOS and Android screens sharing design tokens and emoji-free vector iconography with `RelayDesk`. |
| **Native Secure Storage** | Rust `keyring` / Native Keychain & Keystore Bridge | Stores paired Desktop Host LAN/Tailscale endpoints and the 256-bit `deviceToken` encrypted at rest. |
| **Realtime Sync Engine** | Reconnecting WebSocket Client + Zustand Store | Hydrates thread snapshots on app launch or foreground resume, queues outbound prompts, and updates worker pills in real time. |
| **QR Pairing Scanner** | `tauri-plugin-barcode-scanner` | Uses native iOS/Android camera APIs to scan `RelayDesk`'s pairing QR code in one step. |
| **Native Link Handoff & Alerts** | `tauri-plugin-opener` & `tauri-plugin-notification` | Opens Google Drive/YouTube links in Safari/Chrome/native apps and alerts the user when background tasks finish. |

---

## 2. Webview Isolation & Split-Tunnel Network Architecture

### 2.1 Tauri v2 Webview Isolation Matrix
Every web surface inside `RelayDesk` is instantiated via `WebviewBuilder` with an explicit storage directory (`app_data_dir/partitions/<partition_id>`) and proxy URL so cookies, `localStorage`, and network routes never cross-contaminate:

| Partition Directory | Consumer Surface | Tauri `.proxy_url()` | WebRTC Guard | Timezone & Locale | Media Blocker |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `partitions/ui` | Main Desktop UI Shell | None (`Direct`) | Default | Host OS default | Off |
| `partitions/agent_[id]` (Direct) | Non-geo-locked AI account (e.g., `@claude_1`) | None (`Direct`) | Default | Host OS default | Optional |
| `partitions/agent_[id]` (Tunnel) | US-locked AI account (e.g., `@muse_us1`) | `socks5://127.0.0.1:[wg_port]` (No fallback) | Suppressed | `America/New_York` / `en-US` | **On** (Blocks `.mp4`/`.webm`/`.m3u8`) |
| `partitions/browser_direct` | Built-in Browser Tab (`Direct` mode) | None (`Direct`) | Default | Host OS default | Off |
| `partitions/browser_us` | Built-in Browser Tab (`US Tunnel` mode) | `socks5://127.0.0.1:[wg_port]` (No fallback) | Suppressed | `America/New_York` / `en-US` | Optional |
| `partitions/browser_smart` | Built-in Browser Tab (`Smart Auto-Bypass`) | `http://127.0.0.1:[smart_port]` (Rust Router) | Suppressed | Host OS default | Off |

### 2.2 Embedded `wireproxy` Sidecar & Fail-Closed Kill Switch
1. **Bundled Cross-Platform Binary:** `wireproxy` binaries compiled for target triples (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc.exe`, `x86_64-unknown-linux-gnu`) are declared under `bundle.externalBin` in `tauri.conf.json`.
2. **Ephemeral Config Materialization:** When a user activates a WireGuard tunnel profile, Rust decrypts the stored WireGuard private key in memory, writes an ephemeral config file to a restricted temporary path (`0600` permissions) appending `[Socks5] BindAddress = 127.0.0.1:[wg_port]`, and spawns the sidecar via `app.shell().sidecar("wireproxy")`.
3. **Exit Country Probe:** Rust opens a SOCKS5 TCP stream through `127.0.0.1:[wg_port]` to `https://ipinfo.io/country` and verifies the response equals `US` before marking the tunnel `Connected (US)`.
4. **Fail-Closed Kill Switch:** Because `WebviewBuilder::proxy_url("socks5://127.0.0.1:[wg_port]")` defines no `DIRECT` fallback, any termination or stall of the `wireproxy` sidecar immediately causes the OS webview engine (`WKWebView` / `WebView2` / `WebKitGTK`) to fail outbound requests with a proxy connection error. A `CommandEvent::Terminated` listener simultaneously flips dependent worker badges to `Tunnel Offline` and pauses queue execution, guaranteeing zero host IP leakage.

### 2.3 Embedded Rust Smart Auto-Bypass Router
For Built-in Browser tabs operating in `Smart Auto-Bypass` mode (`partitions/browser_smart`), Tauri routes traffic through an internal Rust HTTP `CONNECT` proxy listening on `127.0.0.1:[smart_port]`:
1. When a browser tab initiates an HTTPS `CONNECT <hostname>:443` handshake, the Rust proxy checks `<hostname>` against the in-memory `HashSet` of bypass domains synced from SQLite (`muse.ai`, `reddit.com`, `vimeo.com`, and user-added domains).
2. **If Matched:** Rust establishes a SOCKS5 tunnel through `127.0.0.1:[wg_port]` (`wireproxy`) and splices the bidirectional TCP streams (`tokio::io::copy_bidirectional`). If `wireproxy` is offline, it drops the connection immediately (fail-closed).
3. **If Unmatched:** Rust dials `<hostname>:443` directly over the host's local ISP interface at 100% native speed.

### 2.4 Pre-Load Initialization Script (Identity Lock & Media Quota Saver)
Before any document script runs inside a tunneled `Webview`, `RelayDesk` injects a deterministic JavaScript guard via `WebviewBuilder::initialization_script(...)`:
* **Timezone & Locale Alignment:** Overrides `Intl.DateTimeFormat.prototype.resolvedOptions` to report `timeZone: "America/New_York"`, `Date.prototype.getTimezoneOffset` to return `300` / `240` (EST/EDT), and `navigator.language` / `navigator.languages` to `["en-US", "en"]`.
* **WebRTC IP Leak Suppression:** Wraps `window.RTCPeerConnection` to filter out `host` ICE candidates (or disable non-proxied UDP candidates) so STUN requests cannot expose local LAN/ISP IP addresses.
* **Heavy-Media Auto-Buffering Blocker:** Intercepts `HTMLMediaElement.prototype.play`, `HTMLMediaElement.prototype.load`, `src` attribute setters, and `fetch` / `XMLHttpRequest` calls targeting `.mp4`, `.webm`, `.m3u8`, or `.mpd` streams—aborting video preloading while leaving text responses and cloud links (`drive.google.com`, `youtube.com`) intact.

---

## 3. Multi-Agent DOM Relay & Site Driver Engine

### 3.1 `@mention` Parser & Routing Directives (Rust Router)
Messages submitted from either `RelayDesk` UI or `RelayClient` pass through a deterministic Rust router:
* `@[alias] [prompt]` — Strips the `@[alias]` prefix and pushes the plain-text prompt into the target worker's `tokio::sync::mpsc` FIFO queue.
* `@auto [prompt]` — Selects the enabled worker currently in `Idle` state with the oldest `last_used_at` timestamp (round-robin load balancing).
* `@all [prompt]` — Enqueues the prompt in parallel across every enabled worker for side-by-side text comparison.

### 3.2 Sequential Worker Queue & Hot Page Thread Affinity
* **Single-Concurrency Lock:** Each worker runs an asynchronous Rust task loop processing one prompt at a time (`maxConcurrency = 1`). If `@muse_us1` is waiting for a cloud video render confirmation, additional `@muse_us1` prompts remain `queued` in SQLite and execute sequentially upon completion.
* **Hot Page Reuse:** Each worker maintains its persistent child `Webview` open on the provider's chat URL (`partitions/agent_[id]`). Follow-up prompts in the same RelayDesk thread inject directly into the active conversation box, preserving multi-turn server context.

### 3.3 Modular Site Driver Interface & Presets
```typescript
export interface SiteDriverConfig {
  id: string;                           // e.g., "muse", "chatgpt", "claude", "gemini", "perplexity", "universal"
  name: string;                         // Display name
  defaultUrl: string;                   // Entry URL loaded on worker boot
  inputSelector: string;                // CSS selector for prompt textarea or contenteditable
  submitSelector?: string;              // Optional send button selector (falls back to Enter key)
  messageSelector: string;              // CSS selector matching assistant response containers
  generatingIndicatorSelector?: string; // CSS selector present only while provider is streaming
  stabilityMs: number;                  // Text stability debounce duration (default: 2500 ms)
}
```
`RelayDesk` ships with built-in JSON driver presets for `muse.ai`, `ChatGPT`, `Claude`, `Google Gemini`, `Perplexity`, and a `Universal Heuristic` driver that locates the largest visible `textarea` or `[contenteditable="true"]` input near the bottom of the viewport.

### 3.4 Hybrid Completion Detection & Text/URL Extraction
1. **Prompt Injection (`webview.eval`):** Focuses `inputSelector`, inserts plain text via native input events (`document.execCommand('insertText', false, prompt)` + `InputEvent` for React/ProseMirror/Quill compatibility), and dispatches `submitSelector.click()` or `Enter`.
2. **Phase A — Streaming Indicator Watch:** If `generatingIndicatorSelector` is configured, the injected observer waits for the stop/streaming element to appear and subsequently vanish from the DOM.
3. **Phase B — Text Stability Debounce:** Polls the latest element matching `messageSelector` every `500 ms`. Once `innerText` and anchor `href` attributes remain unchanged for `stabilityMs` (`2,500 ms`), the observer posts the extracted payload back to Rust via `window.__TAURI_INTERNALS__.invoke('worker_report_result', payload)`.
4. **URL Extraction:** Extracts all `a[href]` elements and plain-text `https://` URLs (`drive.google.com`, `youtube.com`, etc.) into a structured `extractedUrls` JSON array saved alongside the plain-text reply in SQLite.

### 3.5 Interactive Visual Element Picker
Inside the Slide-Over Account Drawer, clicking **Calibrate Selectors** evaluates an interactive overlay script inside that worker's child `Webview`. Hovering over elements highlights them with a `2px solid #2563EB` outline; clicking records the CSS selector path sequentially for:
1. Chat Input Box (`inputSelector`)
2. Send Button (`submitSelector`, skippable)
3. Streaming Stop Button (`generatingIndicatorSelector`, skippable)
4. Assistant Response Bubble (`messageSelector`)

Captured selectors are persisted via Tauri command `save_account_custom_selectors` into SQLite without restarting the application.

---

## 4. Desktop-to-Mobile Bridge Protocol (`RelayDesk` and `RelayClient`)

### 4.1 Network Reachability & QR Code Pairing Handshake
* **Axum Interface Binding:** `RelayDesk` binds its embedded Axum server (`0.0.0.0:47821`) across local Wi-Fi (LAN) and/or the host's private **Tailscale** IP (`100.x.y.z`), allowing `RelayClient` to connect on home Wi-Fi or remotely over cellular networks without exposing public router ports.
* **QR Code Payload:**
  ```json
  {
    "v": 1,
    "hostName": "MacBook-Pro-Host",
    "endpoints": ["http://192.168.1.15:47821", "http://100.84.12.9:47821"],
    "pairingCode": "one-time-32-char-cryptographic-secret"
  }
  ```
* **Token Exchange:** `RelayClient` scans the QR code via `tauri-plugin-barcode-scanner`, probes the listed endpoints in parallel via `GET /api/health`, selects the lowest-latency reachable host, and calls `POST /api/pair/exchange` with `{ pairingCode, deviceName, platform }`. `RelayDesk` invalidates the single-use `pairingCode`, issues a revocable 256-bit `deviceToken`, and stores its SHA-256 hash in SQLite.

### 4.2 REST Bridge Endpoints (Axum)

| Method & Path | Auth | Request / Response Summary | Purpose |
| :--- | :--- | :--- | :--- |
| `GET /api/health` | None | Returns `{ ok: true, hostName, version }` | Allows `RelayClient` to test LAN vs. Tailscale endpoint reachability. |
| `POST /api/pair/exchange` | `pairingCode` | Body: `{ pairingCode, deviceName, platform }` -> `{ deviceToken, hostId }` | Exchanges QR code secret for a permanent bearer token. |
| `POST /api/devices/revoke` | Tauri IPC | Revokes a paired mobile device token immediately | Terminates active WebSocket sessions for lost or old phones. |

### 4.3 WebSocket Event Contract (`ws://[host]:47821/ws?token=[deviceToken]`)

| Event Type | Direction | Payload Structure | Purpose |
| :--- | :--- | :--- | :--- |
| `sync.snapshot` | `RelayDesk` to `RelayClient` | `{ threads, messages, workers, tunnels }` | Hydrates full mobile state on initial connect or phone unlock. |
| `chat.send` | `RelayClient` to `RelayDesk` | `{ clientMsgId, threadId, rawText }` | Dispatches a remote `@mention` message into the Rust relay router. |
| `chat.ack` | `RelayDesk` to `RelayClient` | `{ clientMsgId, serverMsgId, status }` | Confirms queue acceptance so mobile clears its sending indicator. |
| `chat.message` | `RelayDesk` to `RelayClient` | `{ messageId, threadId, senderAlias, text, extractedUrls, createdAt }` | Pushes completed AI text reply and cloud URLs to all clients. |
| `worker.status` | `RelayDesk` to `RelayClient` | `{ alias, status, queueLength }` | Updates live worker availability pills (`idle`, `busy`, `login_required`, `tunnel_offline`). |

### 4.4 Background-Resilient Mobile Delegation Flow
1. User types `@muse_us1 generate a 30s aerial shot and upload to Google Drive` in `RelayClient` (Tauri iOS/Android) and immediately locks their phone screen.
2. `RelayDesk` receives `chat.send` over Axum WebSocket, saves the user message in SQLite, injects the prompt into `@muse_us1`'s background `Webview`, and waits asynchronously in Rust for the cloud provider to finish.
3. When `@muse_us1` outputs the completion text and Google Drive URL, `RelayDesk` persists the reply in SQLite (`messages` table) and broadcasts `chat.message`.
4. When the user unlocks `RelayClient`, the WebSocket client reconnects, receives `sync.snapshot`, and displays the tappable Google Drive card ready to open via `tauri-plugin-opener`.

---

## 5. UI/UX Design System & Interface Specifications

### 5.1 Core UI/UX Rules
* **Clean, Emoji-Free Interface:** Strictly zero emojis across navigation rails, status pills, notifications, or documentation. All visual indicators use crisp `1.5px` stroke vector icons (Lucide icon set) and semantic color badges.
* **Light Mode & Dark Mode:** Automatic synchronization with OS theme preference plus an explicit manual toggle in the navigation rail.
* **Skeleton Loading States:** Animated structural skeleton placeholders appear during initial worker hydration, Account Drawer loading, mobile initial sync, and active AI generation (`Awaiting response from @muse_us1...`).
* **Color-Coded Network & Status Semantics:**
  * **Emerald (`#10B981`):** `Direct` ISP connection / Worker `Idle` & Ready.
  * **Amber (`#F59E0B`):** `US Tunnel` active / Worker `Busy` generating.
  * **Sky Blue (`#0EA5E9`):** `Smart Auto-Bypass` Rust router mode.
  * **Rose (`#EF4444`):** `Tunnel Offline` / `Login Required` / Fail-Closed Kill Switch triggered.

### 5.2 Semantic Color Token System

| Token Role | Light Mode Hex | Dark Mode Hex | Application Surface |
| :--- | :--- | :--- | :--- |
| `--bg-canvas` | `#F8FAFC` | `#090D16` | Primary application shell canvas |
| `--bg-surface` | `#FFFFFF` | `#111827` | Message stream, sidebars, browser toolbar |
| `--bg-elevated` | `#F1F5F9` | `#1E293B` | Composer input, hover states, link cards |
| `--border-subtle` | `#E2E8F0` | `#1E293B` | Panel dividers, card borders, input outlines |
| `--text-primary` | `#0F172A` | `#F8FAFC` | Primary chat text, headings, active labels |
| `--text-secondary` | `#475569` | `#94A3B8` | Timestamps, platform tags, helper captions |
| `--accent-primary` | `#2563EB` | `#3B82F6` | Active navigation, `@mention` badges, primary actions |

### 5.3 Typography & Scale
* **Primary UI & Chat Font:** `Inter` (`14px` base chat body, `13px` sidebar metadata, `18px` SemiBold section headers).
* **Technical & Monospace Font:** `JetBrains Mono` (`12.5px` for `@alias` pills, loopback SOCKS5 addresses, exit IP readouts, CSS selectors, and URLs).

### 5.4 `RelayDesk` Desktop Layout Geometry (Minimum `1024 x 680 px`)
Because Tauri child `Webview` instances render as native OS child views positioned by bounding rectangles (`LogicalPosition` + `LogicalSize`), React UI overlays (modals, dropdowns, Account Drawer) coordinate their bounding boxes with Rust via `ResizeObserver` so native webviews never clip modal popovers:
1. **Left Navigation Rail (`56 px` fixed width):**
   * Top icons: `Relay Chat`, `Built-in Browser`, `Tunnel Manager`, `Mobile Pairing`.
   * Bottom icons: `Light / Dark Theme Toggle`, `Settings`.
2. **Contextual Secondary Sidebar (`260 px` collapsible):**
   * **In Relay Chat Mode:** Thread switcher list at top + **Workers Pool Panel** at bottom displaying each account's `@alias`, provider name, network badge (`Direct` or `US Tunnel`), live status dot, and quick actions (`Open View`, `Sleep / Wake`).
   * **In Built-in Browser Mode:** Open tabs list (each showing its active network mode icon) and quick-toggle list of Smart Auto-Bypass domains.
3. **Primary Workspace (`flex-1`):**
   * **Unified Relay Chat View:** Top header with active thread title and online worker count; scrollable message timeline rendering user prompts, `@alias` responses, and clickable **Cloud Link Cards** (`Open in Direct Browser` / `Copy URL`); bottom composer bar with `@` autocomplete popover.
   * **Built-in Fast Browser View:** Back/Forward/Reload buttons, unified URL address bar, interactive **Network Mode Switcher Pill** (`Direct` | `US Tunnel` | `Smart Auto-Bypass`), `+ Bypass Domain` button, and positioned child `Webview` viewport.
4. **Slide-Over Account Drawer (`520 px–640 px` right overlay):**
   * Repositions the selected account's live child `Webview` into the drawer bounds for native login, CAPTCHA/2FA completion, and the **Visual Element Picker** calibration bar.

### 5.5 `RelayClient` Mobile Screens (Tauri v2 iOS & Android)
1. **Host Connection & QR Scanner Screen:**
   * Native barcode scanner view (`tauri-plugin-barcode-scanner`) to scan `RelayDesk`'s pairing QR code, plus a manual IP + Pairing Code entry sheet.
   * Saved Hosts list displaying live reachability (`LAN Connected`, `Tailscale Connected`, or `Host Unreachable`).
2. **Unified Group Chat Screen:**
   * **Top Header:** Host status indicator, active thread selector, and tappable worker count badge (`3 Ready, 1 Busy`).
   * **Chat Stream:** Chronological message feed with distinct `@alias` headers and tappable external cloud link cards that open natively via `tauri-plugin-opener`.
   * **Composer & Quick-Mention Bar:** Horizontal scrollable pill bar (`@auto`, `@muse_us1`, `@claude_1`, `@gpt_1`) docked directly above the text input for single-thumb mention insertion.
3. **Worker Status Bottom Sheet:**
   * Displays every desktop AI account, its active network route (`Direct` vs. `US Tunnel`), current queue length, and alert banners if an account requires desktop login attention.

### 5.6 Keyboard-First Desktop Shortcuts

| Shortcut | Context | Action |
| :--- | :--- | :--- |
| `Cmd/Ctrl + 1` | Global | Switch to Unified Group Chat Relay |
| `Cmd/Ctrl + 2` | Global | Switch to Built-in Multi-Tab Fast Browser |
| `Cmd/Ctrl + K` | Global | Open Command Palette (jump to account drawer, toggle tunnel, create thread) |
| `Cmd/Ctrl + T` / `W` | Built-in Browser | Open new tab / Close active tab |
| `Cmd/Ctrl + Shift + U` | Built-in Browser | Cycle active tab network mode (`Direct` -> `US Tunnel` -> `Smart Auto-Bypass`) |
| `Enter` / `Shift + Enter` | Chat Composer | Send `@mention` prompt / Insert newline |

---

## 6. Security, Encryption & Commercial BYOK Architecture

* **At-Rest Secret Encryption:** WireGuard private keys, proxy credentials, and mobile pairing secrets stored in SQLite are encrypted in Rust with **AES-256-GCM** using a master key stored in the host OS keychain (`keyring` crate on Desktop; native iOS Keychain / Android Keystore on Mobile).
* **Tauri Capabilities & ACL Hardening:** Tauri v2 capability files (`src-tauri/capabilities/*.json`) restrict privileged commands (`spawn_wireproxy`, `save_tunnel_secret`, `revoke_mobile_device`) exclusively to the main `ui` window label; untrusted AI provider and browser webviews have zero access to Tauri IPC commands except the scoped `worker_report_result` callback.
* **Strict BYOK Commercial Readiness:** Neither `RelayDesk` nor `RelayClient` ships with embedded VPN credentials or shared vendor accounts. Users import their own WireGuard `.conf` files or SOCKS5 endpoints, ensuring full compliance with third-party VPN Terms of Service when distributed commercially.
