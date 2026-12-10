# USER_GUIDE.md — RelayDesk & RelayClient User Guide

**Ecosystem Name:** RelayDesk (Desktop Host) & RelayClient (Mobile Remote Companion)  
**Version:** 1.3.0 (Tauri v2 Unified Stack)  
**Document Status:** Final Documentation  
**Supported Platforms:**
* **RelayDesk (Desktop Host):** macOS 14.0+ (Apple Silicon & Intel), Windows 10/11, Linux (x64/arm64)  
* **RelayClient (Mobile Companion):** iOS 16.0+, Android 10+  

---

## 1. System Overview: Text-Only Cloud Orchestration

### 1.1 Core Concept
**RelayDesk** and **RelayClient** form a two-application personal AI orchestration ecosystem that connects directly to the **official web chat interfaces** of multiple AI providers (`muse.ai`, Claude, ChatGPT, Google Gemini, Perplexity, and custom web agents) inside a single unified workspace—eliminating per-token API fees and manual tab switching.

All heavy computation—including long-form reasoning, image generation, and multi-minute video rendering—executes **100% on the upstream AI providers' cloud servers**. Your desktop computer performs zero local video rendering; instead, **RelayDesk** operates strictly as a lightweight **text-only portal** that injects plain-text prompts and extracts text replies and cloud links.

### 1.2 Division of Responsibilities
1. **RelayDesk (Desktop Host Portal):**
   * Runs isolated web sessions for multiple AI accounts simultaneously in the background.
   * Embeds a per-session `wireproxy` split-tunnel engine to lock specific geo-restricted accounts (such as `muse.ai`) to a US exit IP without running a system-wide VPN.
   * Provides a Built-in Multi-Tab Fast Browser where each tab independently switches between `Direct`, `US Tunnel`, and `Smart Auto-Bypass` modes.
   * Hosts an authenticated local Bridge Server (over LAN and/or Tailscale) and stores all threads and settings in local SQLite.
2. **RelayClient (Mobile Remote Companion):**
   * Runs as a thin client on iOS and Android connected to `RelayDesk`.
   * Contains zero embedded AI browser views and zero mobile VPN tunnels, preserving battery life and ensuring multi-minute cloud generation tasks continue uninterrupted on your desktop even after you lock your phone screen.

---

## 2. Prerequisites & Installation

### 2.1 System & Network Requirements
* **Host Computer (`RelayDesk`):** At least 8 GB RAM (16 GB recommended when running more than 5 active AI workers concurrently) and a stable internet connection.
* **Mobile Device (`RelayClient`):** iOS 16.0+ or Android 10+ connected to the same local Wi-Fi network (LAN) as your computer, or connected via **Tailscale** for remote access over cellular data.
* **BYOK Tunnel Credentials (Optional):** To route specific AI accounts or browser tabs through the United States without an OS-level VPN, prepare a standard **WireGuard (`.conf`)** configuration file for a US server from your chosen VPN provider or a **SOCKS5** proxy URL.

### 2.2 Installation Steps
1. **Install `RelayDesk` on Desktop:** Run the native installer for your operating system (`.dmg` on macOS, `.msi`/`.exe` on Windows, or `.AppImage`/`.deb` on Linux) and launch the application.
2. **Install `RelayClient` on Mobile:** Install `RelayClient` on your iOS or Android device.
3. **Set Up Tailscale (Optional for Remote Access):** To send commands from outside your home or office Wi-Fi, install **Tailscale** on both your host computer and mobile device using the same Tailscale account so both devices receive reachable private mesh IPs (`100.x.y.z`).

---

## 3. Configuring Split-Tunnel Networking (US Region Lock)

Split-tunneling routes only designated AI workers or browser tabs through a US exit IP while keeping all other desktop applications at 100% native ISP speed.

### 3.1 Importing a BYOK WireGuard or SOCKS5 Tunnel
1. Click the **Tunnel Manager** icon in the left navigation rail of `RelayDesk`.
2. Click **Add Tunnel Profile**.
3. Enter a descriptive label (for example, `US-East Windscribe`), select the protocol (**WireGuard `.conf`** or **SOCKS5 Proxy**), and upload or paste your configuration file.
   * *Security Note:* WireGuard private keys are encrypted immediately using **AES-256-GCM** and protected by your host OS credential vault (macOS Keychain, Windows Credential Manager, or Linux Secret Service).
4. Click **Connect & Verify**. `RelayDesk` starts its embedded `wireproxy` sidecar and verifies the exit IP country.
5. Confirm that the status indicator turns emerald green and displays **Connected (US)**.

### 3.2 Fail-Closed Kill Switch Protection
If your internet connection drops or the `wireproxy` tunnel disconnects unexpectedly, `RelayDesk` immediately blocks outbound traffic on all dependent AI workers and `US Tunnel` browser tabs (`Tunnel Offline`). Traffic never falls back to your local ISP IP, preventing accidental region exposure.

---

## 4. Onboarding & Managing Multi-Account AI Workers

You can register multiple accounts from the same platform (such as three separate `muse.ai` accounts) alongside accounts from different providers (`Claude`, `ChatGPT`, `Gemini`, `Perplexity`) in one workspace.

### 4.1 Adding an AI Account
1. Open the **Relay Chat** view, locate the **Workers Pool** panel in the left sidebar, and click **Add Account**.
2. Complete the account configuration fields:
   * **Alias (`@mention` Handle):** Enter a short identifier without spaces or `@` (for example, `muse_us1`, `claude_1`, `gpt_research`). You will use `@<alias>` in chat to address this account.
   * **Platform / Site Driver:** Select the matching preset (`Muse AI`, `ChatGPT`, `Claude`, `Google Gemini`, `Perplexity`, or `Universal Heuristic AI`).
   * **Network Mode:**
     * Select **Direct** for globally accessible AI platforms (such as Claude or ChatGPT) to run at full native ISP speed without consuming tunnel bandwidth.
     * Select **Tunnel (US)** for region-restricted platforms requiring a US exit IP (such as `muse.ai`).
   * **Save Tunnel Quota (Block Auto-Buffer Media):** Keep this toggle enabled on tunneled accounts so embedded `.mp4`, `.webm`, and `.m3u8` preview players do not auto-buffer video streams over your VPN quota.
3. Click **Save & Open Account View**.

### 4.2 Logging In via the Account Drawer
1. The **Slide-Over Account Drawer** opens on the right side of the window, loading the AI provider's official web login page inside an isolated storage partition.
2. Sign in natively (including any 2FA or CAPTCHA prompts).
3. Once the main chat interface loads, close the drawer. The worker's status indicator in the sidebar turns emerald green (**Idle / Ready**).

### 4.3 Calibrating Custom Web AI Interfaces (Visual Element Picker)
If you add a custom web AI tool or an existing provider updates its page layout:
1. Click **Open View** next to the account in the sidebar to open the Account Drawer.
2. Click **Calibrate Selectors** in the drawer toolbar.
3. Follow the four-step on-screen guide by hovering over and clicking the target elements directly on the page:
   * **Step 1:** Click the message input box (`Chat Input`).
   * **Step 2:** Click the send button (`Send Button`, or skip if submitted via `Enter`).
   * **Step 3:** Click the stop-generating button (`Streaming Indicator`, skippable).
   * **Step 4:** Click the latest AI response bubble (`Assistant Message`).
4. Click **Save Calibration**. The custom CSS selectors save to SQLite immediately without requiring an app restart.

### 4.4 Memory Management (`Sleep` and `Wake`)
To reduce RAM usage when managing many accounts, click **Sleep** next to any idle worker in the sidebar. Its background webview unloads from memory while preserving login cookies on disk; click **Wake** at any time to restore the session without logging in again.

---

## 5. Using the Unified Group Chat Relay (`@mention`)

All active AI accounts appear inside one unified group chat stream, allowing you to delegate tasks across models without switching tabs.

### 5.1 `@mention` Routing Directives
Type `@` in the chat composer to trigger real-time autocomplete, followed by your prompt:

| Command Syntax | Routing Behavior | Example Prompt |
| :--- | :--- | :--- |
| **`@[alias] [prompt]`** | Routes the prompt exclusively to one specific worker account. | `@claude_1 Write three 30-second video script concepts for a minimalist desk setup.` |
| **`@auto [prompt]`** | Dispatches to the least-recently-used `Idle` worker in the active pool. | `@auto Summarize these bullet points into a concise executive brief.` |
| **`@all [prompt]`** | Broadcasts the same prompt in parallel across every enabled worker for side-by-side comparison. | `@all Propose five tagline options for a local-first desktop app.` |

### 5.2 Sequential Worker Queuing
Each worker processes one active request at a time (`maxConcurrency = 1`) to prevent session collisions. If you send a second prompt to `@muse_us1` while its first task is still running, the second prompt queues automatically (`Queued`) and dispatches as soon as the first response completes.

### 5.3 Bandwidth-Saving Workflow for Cloud Video Generation
When using region-locked video agents over a capped WireGuard tunnel (such as a 10 GB/month plan):
1. Instruct the AI inside your prompt to **upload the finished video directly to Google Drive or YouTube** and return only the shareable link in chat.
2. Because **Save Tunnel Quota** blocks in-chat video auto-buffering, tunnel consumption stays at a few kilobytes per interaction.
3. When the Google Drive or YouTube URL appears in `RelayDesk`, click the rendered **Cloud Link Card**. `RelayDesk` opens the link in a **Direct** Built-in Browser tab so you can preview or download the full-resolution file at 100% local ISP speed without using any tunnel data.

---

## 6. Using the Built-in Multi-Tab Fast Browser

`RelayDesk` includes an integrated multi-tab browser accessible from the left navigation rail, allowing each tab to use an independent network route.

### 6.1 Address-Bar Network Modes
Click the network mode pill on the left edge of the browser address bar to switch the active tab between three modes:

| Network Mode | Indicator Color | Routing Behavior & Best Use |
| :--- | :--- | :--- |
| **Direct** | Emerald Green | Connects directly through your local ISP at full native speed. Best for downloading files from Google Drive, local streaming, and everyday browsing. |
| **US Tunnel** | Amber | Routes all tab traffic through your active US `wireproxy` tunnel and locks timezone/locale to US. Best for accessing ISP-blocked websites and US-only services without an OS VPN. |
| **Smart Auto-Bypass** | Sky Blue | Connects general websites via **Direct** at full speed while automatically routing domains listed in your bypass table through the **US Tunnel**. |

### 6.2 One-Click Auto-Bypass Domain Rules
1. If a website fails to load in **Direct** mode due to local ISP restrictions, click **+ Bypass Domain** in the address bar.
2. `RelayDesk` adds the hostname to your local `Smart Auto-Bypass` rule list and immediately reloads the tab through your US tunnel.

---

## 7. Pairing & Operating `RelayClient` (iOS & Android)

`RelayClient` lets you monitor desktop workers and dispatch `@mention` commands remotely from your phone.

### 7.1 Pairing via QR Code
1. Ensure **RelayDesk** is open and running on your desktop computer.
2. Click **Mobile Pairing** in `RelayDesk`'s left navigation rail to display a single-use **Pairing QR Code** (valid for 5 minutes).
3. Open **RelayClient** on your iOS or Android device and tap **Scan QR Code**.
4. Scan the QR code on your computer screen. `RelayClient` automatically tests both LAN and Tailscale endpoints, stores an encrypted bearer token in your phone's Keychain/Keystore, and syncs your chat threads.

### 7.2 Lock-Screen Resilient Mobile Delegation
1. Tap a quick-mention pill (`@muse_us1`, `@claude_1`, `@auto`) above the mobile keyboard, type your prompt, and tap **Send**.
2. You can immediately **lock your phone screen or switch to another app**. `RelayDesk` maintains the cloud session on your desktop until the AI provider finishes generating the output.
3. When you unlock `RelayClient`, the completed text reply and tappable Google Drive or YouTube cards synchronize automatically and open in your phone's native browser using mobile Wi-Fi or cellular data.

### 7.3 Revoking a Paired Device
To disconnect a lost or old mobile device, open **Mobile Pairing** in `RelayDesk`, locate the device under **Paired Devices**, and click **Revoke** to invalidate its access token immediately.

---

## 8. Keyboard Shortcuts & Troubleshooting

### 8.1 Desktop Keyboard Shortcuts (`RelayDesk`)

| Shortcut | Scope | Action |
| :--- | :--- | :--- |
| `Cmd/Ctrl + 1` | Global | Switch to Unified Group Chat Relay |
| `Cmd/Ctrl + 2` | Global | Switch to Built-in Multi-Tab Fast Browser |
| `Cmd/Ctrl + K` | Global | Open Command Palette |
| `Cmd/Ctrl + T` / `W` | Built-in Browser | Open new tab / Close active tab |
| `Cmd/Ctrl + Shift + U` | Built-in Browser | Cycle active tab network mode (`Direct` -> `US Tunnel` -> `Smart Auto-Bypass`) |
| `Enter` / `Shift + Enter` | Chat Composer | Send `@mention` prompt / Insert newline |

### 8.2 Troubleshooting Reference

| Symptom / Status Badge | Common Cause | Resolution |
| :--- | :--- | :--- |
| **Worker Status: `Tunnel Offline`** | Host internet dropped or `wireproxy` exited, triggering the fail-closed Kill Switch. | Open **Tunnel Manager**, verify host internet connectivity, and click **Reconnect** on your US tunnel profile. |
| **Worker Status: `Login Required`** | Provider session cookies expired or a security/CAPTCHA challenge appeared. | Click **Open View** next to the account in the sidebar, log in or solve the challenge inside the Account Drawer, and close the drawer. |
| **Prompt sent but reply not captured** | Upstream AI provider updated its web DOM layout. | Open the account's **Account Drawer**, click **Calibrate Selectors**, and re-select the input and assistant response elements. |
| **Exit Country Mismatch Alert** | Imported WireGuard `.conf` points to a non-US server location. | Export a WireGuard `.conf` file from a **United States** server location and update the profile in **Tunnel Manager**. |
| **`RelayClient` cannot reach Desktop Host** | Host computer went to sleep, `RelayDesk` is closed, or devices are on separate networks without Tailscale. | Prevent the host computer from sleeping, keep `RelayDesk` open, and ensure both devices share Wi-Fi or are signed into **Tailscale**. |
| **Website blocked in `Direct` browser tab** | Local ISP blocks DNS/SNI access to the target domain. | Switch the tab's address-bar pill from **Direct** to **US Tunnel**, or click **+ Bypass Domain** to add the domain permanently. |
