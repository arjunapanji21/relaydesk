# RelayDesk & RelayClient — Project Plan

Source of truth: `docs/` — PRD v1.2.0, DESIGN / DATABASE / FLOWCHART / guides v1.3.0 (Tauri v2 Unified Stack).
Status: started 2026-12-10. Specs read in full. M0 done. M1 done 2026-12-10 (verified, see M1 section). UI prototype delivered earlier (Delivery Gate PASS). M2 done 2026-12-11 (verified, uploaded to GitHub, Actions run #36 green — head 3f46521). M3 done 2026-12-11 (verified). M4 done 2026-12-11 (verified). M5 done 2026-12-11 (verified — see M5 section). All M0–M5 uploaded to GitHub 2026-12-11 via browser (bulk) + 14 files via connector before the browser-only rule; head c664b07, 74 commits total. Mobile workflow fixed 2026-12-11 (SDK setup, commit c59783b): Actions run #6 green — first RelayClient debug APK built (relayclient-debug-apk, 131 MB); desktop run #74 green on the same head. Desktop release bundles added 2026-12-12 (commit 9d51ab2): build.yml now uploads per-OS release artifacts; run #76 green — relaydesk-linux 87.8 MB, relaydesk-macos 3.52 MB, relaydesk-windows 6.4 MB. Account-view fix 2026-12-14 (7 commits, head 54d541e, 85 commits): first real-device test on Arjuna's Mac found four bugs — (1) the account webview covered the whole drawer, burying the close/mark-signed-in controls; the drawer now keeps a control panel above a placeholder rect it reports to Rust (ResizeObserver, same pattern as BrowserView), and closing the drawer closes the webview; (2) no automatic login detection existed — a 2 s login-state probe now flips login_required→idle when the chat input appears (and idle→login_required when a password field reappears); (3) queued jobs were never released on view-open or status→idle — both now call try_execute_next, which is gated on idle so prompts never inject into a sign-in page; (4) observer/picker IPC sent flat arguments while the commands take a `payload` object, so completion reports would never have deserialised — both scripts now wrap in `payload`, locked by tests. Verified: cargo test relay-core 108 passed, npm build passed, cargo check passed; desktop run #84 and head run #86 green. RelayClient signed release done 2026-12-14: keystore created (alias relaydesk), 4 signing secrets installed, mobile.yml release steps uploaded (5b01167, head 87 commits), first signed run #8 green — relayclient-release-apk 16.3 MB. Second real-device test 2026-12-14: login detection works (worker Idle), but replies arrived empty and prompts queued forever with the drawer closed. Root causes + fixes: (1) injection relied on synthetic Enter and non-React text setting — now native prototype setter for textarea/input, execCommand for contenteditable, submit-button click with Enter fallback, one retry if the composer still holds the prompt; migration 003 gives the Muse driver send-button aria selectors. (2) Observer completed on empty-but-stable text when the message selector matched nothing — now a baseline guard reports only new replies, Rust never completes on empty text, and a 180 s reply timeout fails the job honestly. (3) Closing the drawer destroyed the webview — now it hides; a hidden background webview is spawned on dispatch so signed-in workers execute with the drawer closed. Playwright fixture tests added (qa/playwright-relay, scripts dumped from relay-core via examples/dump_scripts.rs): 3 passed — React-controlled textarea, contenteditable + stop indicator, selector-mismatch silence. cargo test 109 passed, npm build + cargo check passed. Exact muse.ai DOM selectors still await inspection on Arjuna's machine (muse.ai is policy-blocked in Archer's browser); live retest on his Mac decides. Round 3, 2026-12-15: Arjuna calibrated selectors in-app (input `textarea.text-text-primary.block:nth-of-type(1)`, reply `div.hatch-chat-groupable-bubble.rounded-22:nth-of-type(1)`) but the queue still stuck behind a `running` job. Three root causes, all fixed: (1) calibrated custom selectors were saved/displayed but NEVER applied — inject/observer/login-probe always used built-in driver selectors; now `effective_driver` overlays them everywhere. (2) Picker selectors carried `:nth-of-type(1)`, pinning the reply selector to one old bubble; `build_selector` now omits nth when classes exist and saved selectors are generalised at load, so his existing calibration works without recalibrating. (3) The observer returned early when nothing was new, starving Rust's 180 s reply timeout (only evaluated on observation) — jobs ran forever; observer now heartbeats with empty text. Plus: heuristic submit-button fallback when the selector misses (icon-only send buttons), inject diagnostics reported to the drawer ("Last dispatch: input found · clicked-heuristic · composer cleared"), per-job Cancel buttons in the drawer, observer started before injection. Verified: cargo test 111 passed, Playwright 4 passed (new calibrated-bubble fixture), npm build + cargo check passed. Round 4, same day: retest diag read "input found · enter-retry · composer still holds the prompt" — the native-setter fill's synthetic input event left muse.ai's send button disabled/absent and Enter did nothing. Fill now uses execCommand("insertText") first (trusted editing pipeline, native setter as fallback), heuristic climbs 8 ancestors accepting [role=button] near the composer plus a document-wide send/kirim label search, submission retries for ~2.5 s, and the diagnostic lists candidate buttons seen. Fixture now requires a trusted input event to enable its send button; Playwright 4 passed, cargo test 111, builds passed. Round 5, same day: round-4 diag on the Mac read "fill=native-setter, buttons=[Attach file], div.backdrop-blur" — execCommand did not take in the hidden WKWebView and muse.ai renders its send button only once framework state holds text, so no button existed to click. Fill is now a checked chain (execCommand → setRangeText + beforeinput/input → native setter + events), Enter carries forced keyCode/which for WebKit, attach/mic/emoji controls are excluded from heuristic fallback, and the heuristic scans the whole document positionally for a portal-rendered send button. Fixture send button moved to a portal that renders only after an input event; Playwright 4 passed. Round 6, same day: Arjuna reported calibration clicks on the send button "did not send" — by design the picker holds the click to record it, but the copy never said so, and the recorded element was the icon (svg/path) inside the button, a selector that never matches the button. Picker now climbs to the closest interactive element for input/submit steps (hover highlight matches what will be recorded), and the chip/drawer copy states calibration clicks never send, with a tip to type first so the send button renders. Round 7 (2026-12-17): Arjuna's retest diag read "clicked-heuristic-retry4, fill=execCommand, buttons=[Attach file]" and the heuristic click opened Finder. At his direction the flow is now Enter-only: fill input → press Enter → read reply bubble → send back to relay chat; all button clicking (selector + heuristic) removed, no stop button. Fixtures send on Enter and trap button clicks; Playwright 4 passed, cargo test 111. Verified live 2026-12-17 07:34–07:35 WIB on Arjuna's Mac: two full round trips (@muse_1 reply returned to the Relay timeline, worker back to Idle) — the relay works. Same morning, at his request: timeline auto-scrolls on send, AI replies auto-scroll only when near the bottom otherwise a floating "N new replies" badge appears; AI reply images now relay too (observer collects bubble <img> sources, migration 004 images_json, bridge/chat.message + client cache carry them, desktop + mobile render them; image-only replies complete). cargo test 112, Playwright 4. Multi-bubble replies (same morning, Arjuna's check): observer now collects every bubble that appeared since the prompt (text joined, images/links from all), skipping user-authored nodes some drivers also match; fixture sends a second bubble and the spec asserts both arrive.

## What it is

Two apps, one text-only orchestration system. No local AI inference, no local video rendering.

- **RelayDesk (desktop host, Tauri v2):** macOS 14+, Windows 10/11, Linux x64/arm64. Rust + tokio core, React 19 + TypeScript + Tailwind frontend. Isolated webviews per AI account (muse.ai, Claude, ChatGPT, Gemini, Perplexity, Universal), `@mention` routing, per-worker FIFO queue (max 1), embedded `wireproxy` split-tunnel (SOCKS5 loopback, fail-closed), built-in multi-tab browser (Direct / US Tunnel / Smart Auto-Bypass), SQLite (`rusqlite`, WAL), Axum HTTP + WebSocket bridge on port 47821.
- **RelayClient (mobile, Tauri v2 Mobile):** iOS 16+, Android 10+. Thin client only: no embedded AI webviews, no mobile VPN. QR pairing, remote `@mention` chat, live worker monitor, lock-screen-resilient delegation.

## Design direction (anti-slop: DESIGN.md is mandatory)

DESIGN.md in `docs/` is the direction. Do not invent another one.

- Tokens: `--bg-canvas` #F8FAFC / #090D16, `--bg-surface` #FFFFFF / #111827, `--accent-primary` #2563EB / #3B82F6, Inter 14px, JetBrains Mono 12.5px for aliases / addresses / selectors.
- Status: Emerald #10B981 Direct / Idle, Amber #F59E0B Tunnel / Busy, Sky #0EA5E9 Smart, Rose #EF4444 Offline / Login Required.
- Emoji-free everywhere. Lucide icons, 1.5px stroke. Light + dark, skeleton loading states.
- Layout RelayDesk: 56px rail, 260px sidebar, flex workspace, 520–640px account drawer.

Anti-slop applies to every UI, user-facing copy, and code comment in this project. Mode: **During** (chosen by Arjuna 2026-12-10) — guide while building, close with the Delivery Gate report.

## Milestones

### M0 — Scaffold (this step)
Monorepo layout, docs in place, toolchain check, plan. Done except the open decisions below.

### M1 — Core shell + database (P0) — DONE 2026-12-10 (verified)
Tauri v2 app scaffolded from the official `create-tauri-app` react-ts template (Tauri 2.8, React 19, Vite 8, TypeScript 6). Rust backend in `apps/relaydesk/src-tauri/` with 4 typed commands (`app_health`, `list_threads_cmd`, `list_workers_cmd`, `list_site_drivers_cmd`); shared DB logic in `crates/relay-core/` (`open_db`, `apply_migrations`, `crash_recovery`, list queries). React shell in `apps/relaydesk/src/` follows DESIGN.md: 56px rail, 260px collapsible sidebar, theme toggle (system default), skeleton loading states, DESIGN.md status pills, emoji-free, Lucide 1.5px icons. Composer is disabled in M1 with an honest note (dispatch is M2); non-M1 rail views state their milestone instead of pretending to work.

Verified 2026-12-10 on this machine:
- `cargo test` (relay-core): 4 passed, 0 failed, 0 warnings — migration schema, idempotency, crash recovery, list queries.
- sqlite3 on the migration: 11 tables, 5 indexes, seed 6 site drivers / 3 bypass domains / 1 General thread / 4 app_settings, journal WAL, integrity ok.
- `npm run build` (tsc + vite): passed, dist 235 KB JS / 11 KB CSS.
- `cargo check` (Tauri app): passed, 0 warnings, 3m 42s. First attempt failed on missing `gdk-3.0` (webkit2gtk dev packages absent); fixed by installing `libwebkit2gtk-4.1-dev`, `libappindicator3-dev`, `librsvg2-dev`, `patchelf` via apt (Ubuntu 24.04).
- `cargo build` (dev): passed, binary `src-tauri/target/debug/relaydesk` (252 MB).
- Runtime: app launched under Xvfb and stayed alive 25 s (killed by timeout); created `~/.local/share/com.relaydesk.app/relaydesk.db` with 11 tables / 5 indexes / seed 6/3/1/4, 0 workers, 0 messages, integrity ok. Direct launch without a display fails at GTK init, as expected on a headless VM — use Xvfb or a real desktop.
- Not yet verified: visual check of the running window (headless VM, no screenshots taken); full `cargo tauri build` release bundle (dev build verified instead).

GitHub upload — repo dibuat ulang 2026-12-11 01:18 WIB (Arjuna: "Lanjut saja langsung"): repo lama (25 commit, ada upload double) dihapus, repo baru https://github.com/arjunapanji21/relaydesk dibuat kosong lalu di-upload ulang 62 file (46 teks + 16 ikon) dalam 17 commit, semua berpesan "M1: Tauri v2 core shell + SQLite database", tanpa duplikat. Head `f147a3c` (migrations). Terverifikasi lewat konektor: 17 commit, file kunci ada (App.tsx, icons/32x32.png, build.yml, db.rs, 001_init.sql, DESIGN.md). Catatan: upload 1 commit tidak bisa lewat web GitHub — halaman Upload files meratakan semua file ke root, jadi dipakai 1 commit per direktori. Run Actions untuk commit-commit awal gagal karena file belum lengkap saat itu; run untuk head commit yang menentukan. GitHub Actions run #16 untuk head f147a3c BERHASIL 2026-12-11 01:26 WIB (8 mnt 45 dtk): ubuntu, macOS, dan Windows semua lolos — build Tauri M1 lolos di ketiga OS. Tidak ada artifacts yang dihasilkan run ini; hanya peringatan non-fatal (deprecation Node.js 20, antrean kapasitas arm64 di macOS). GitHub Actions run #36 untuk head M2 `3f46521` BERHASIL 2026-12-11 10:05 WIB (9 mnt 58 dtk): ubuntu, macOS, dan Windows semua lolos. Tidak ada artifacts; hanya peringatan non-fatal (deprecation Node.js 20, antrean arm64 macOS). **Desktop release (commit 9d51ab2, 2026-12-12):** `build.yml` kini meng-upload bundle release per OS sebagai artefak (`relaydesk-macos` .dmg, `relaydesk-windows` .msi + NSIS .exe, `relaydesk-linux` .AppImage + .deb) dengan `if-no-files-found: error`. **Run #76 BERHASIL 2026-12-12 (11 mnt 5 dtk):** ubuntu, macOS, Windows semua lolos; artefak relaydesk-linux 87,8 MB, relaydesk-macos 3,52 MB, relaydesk-windows 6,4 MB. Bundle UNSIGNED (tanpa sertifikat Apple Developer / code-signing di CI) — Gatekeeper macOS dan SmartScreen Windows akan memberi peringatan saat instalasi sampai signing ditambahkan. Peringatan non-blocking: deprecation Node.js 20, antrean arm64 macOS.

### M2 — Workers + @mention relay (P0) — DONE 2026-12-11 (verified, see below)
Isolated webview partitions per account, site driver presets, prompt injection + hybrid completion detection (streaming indicator + 2,500 ms stability debounce), text + URL extraction, `@alias` / `@auto` / `@all` routing, FIFO queue, thread affinity, account drawer with native login.

What was built:
- `crates/relay-core` (pure, unit-tested, no webview dependency): `router.rs` — @mention parsing + @alias/@auto/@all resolution (least-recently-used idle, shortest-queue fallback); `queue.rs` — persistent FIFO in `worker_queue` (max concurrency 1, enqueue/pop/complete/fail in transactions); `completion.rs` — hybrid `CompletionTracker` (Phase A streaming indicator, Phase B text+href stability debounce, per-driver `stability_ms`) + URL extraction (plain-text + `a[href]`, domains, deduped); `worker.rs` — `partitions/agent_<id>` dirs, pre-load guard script (timezone America/New_York, en-US, WebRTC host-candidate suppression, .mp4/.webm/.m3u8 blocker), prompt-injection script (JSON-escaped, execCommand + InputEvent, submit-button or Enter fallback), 500 ms observer script posting to `worker_report_result`.
- `apps/relaydesk/src-tauri`: 8 new typed commands (`dispatch_cmd`, `list_messages_cmd`, `list_queue_cmd`, `create_account_cmd`, `set_worker_status_cmd`, `open_account_view_cmd`, `close_account_view_cmd`, `worker_report_result`) plus the M1 four; `worker_host.rs` — isolated `WebviewBuilder` child per account (`unstable` feature, `.data_directory()`, init script, drawer bounds 600px), `open` refuses tunnel-mode workers honestly (tunnel is M3); `capabilities/worker.json` — remote IPC scope for the five provider domains on window `main` (known limitation documented in the file: grants `core:default` to those origins; narrowing to one command is an M4 hardening task). No migration 002: the 001 schema already supports all of M2 (accounts, queue, messages with `extracted_urls_json`).
- React shell: composer enabled with real @mention autocomplete (workers + @auto/@all) and quick-mention chips; live timeline rendering real messages + extracted link cards (Copy / Open via opener plugin); Workers Pool with real status + queue depth, click opens the 600px account drawer (driver, partition, debounce, Open/Close account view, Mark as signed in, Sleep/Wake, Mark login required); Add Account form (alias validation, driver select, Direct only — tunnel labelled M3); 3 s live refresh of workers/messages/queue.

Verified 2026-12-11 on this machine:
- `cargo test` (relay-core): 34 passed, 0 failed, 0 warnings — routing, FIFO + max-concurrency-1, completion debounce, URL extraction, script builders.
- `npm run build` (tsc + vite): passed, dist 249.60 KB JS / 13.84 KB CSS.
- `cargo check` (Tauri app): passed, 0 warnings.
- `cargo build` (dev): passed, binary `src-tauri/target/debug/relaydesk` (262,685,488 bytes).
- Runtime: app launched under Xvfb and stayed alive 25 s (killed by timeout); created `~/.local/share/com.relaydesk.app/relaydesk.db` with 11 tables / 5 indexes / seed 6/1/4, 0 workers, 0 messages, integrity ok, WAL.
- Toolchain note: the apt dev packages from M1 (`libwebkit2gtk-4.1-dev` etc.) were gone when M2 started — the VM had been rebuilt. Reinstalled them; `libappindicator3-dev` now conflicts with the installed `libayatana-appindicator3-1`, so the ayatana fork was used instead (`libayatana-appindicator3-dev` 0.5.93, already present; installed `libwebkit2gtk-4.1-dev`, `librsvg2-dev`, `patchelf`, `libgtk-3-dev`, `libgdk-pixbuf-2.0-dev`). Apt installs live outside the home directory and may not survive a VM replacement.

Honestly not yet working / not verified:
- No end-to-end relay with a real AI account was tested here: dispatch enqueues persistently and injects only when the target worker's account view is open and signed in; on this headless VM there are no signed-in accounts, so prompts stay `pending`/`awaiting_webview` and the UI says so. Real login + first reply needs Arjuna's computer and his accounts.
- The observer callback (`worker_report_result` from provider pages) depends on the new `worker` capability; it is registered (generated `capabilities.json` lists it) and the command is unit-covered at the core level, but no live provider page has invoked it yet.
- No visual check of the running window (headless VM, no screenshots taken); no release bundle built.

### M3 — Split-tunnel + guards (P0) — DONE 2026-12-11 (verified, see below)
`wireproxy` sidecar manager, BYOK tunnel profiles (AES-256-GCM, OS keychain), per-account/per-tab routing, fail-closed kill switch, pre-flight US geo guard, timezone/locale/WebRTC/media blockers, Smart Auto-Bypass Rust CONNECT proxy.

What was built:
- `crates/relay-core` (pure, unit-tested): `crypto.rs` — AES-256-GCM encrypt/decrypt (fresh 12-byte nonce), master-key generation, strict WireGuard `.conf` parsing (PrivateKey must decode to 32 bytes), SOCKS5/HTTP proxy-URL validation, profile metadata validation; `secret_store.rs` — `MasterKeyStore` trait with `UnavailableKeychain` (typed `SecretError::KeychainUnavailable`) and a test-only in-memory store; `tunnel.rs` — tunnel-profile/bypass-domain/worker-routing SQLite CRUD, `route_host()` (case-insensitive, subdomain matching, FailClosed when a matched domain's tunnel is down), `KillSwitch` enum state machine (Disarmed/Armed/Triggered, first-reason kept, explicit `reset()` only — a stop never disarms a trip), `check_geo_guard()` (pass only on observed match when `require_us_exit`; Unknown blocks, fail-closed), `parse_country_response()` (bare 2-letter code only); `sidecar.rs` — `wireproxy` resolution from PATH (reports `NotInstalled`, never downloads), ephemeral `0600` config materialisation deleted right after spawn, SOCKS5 greeting/CONNECT handshake, loopback health probe, exit-country probe via SOCKS5 + plain HTTP (no TLS stack in this build — see limits); `smart_proxy.rs` — Rust HTTP CONNECT proxy on 127.0.0.1 (matched domain → SOCKS5 via tunnel, unmatched → DIRECT, matched with no tunnel → connection dropped, fail-closed); `worker.rs` — tunnel guard script now also locks geolocation to New York (40.7128, -74.0060) plus a new `init_script_direct()` that keeps host timezone/locale/WebRTC and applies only the media blocker when opted in.
- `migrations/002_tunnel_secret_state.sql` — adds `secret_state` (`missing`/`stored`, default `missing`) to `tunnel_profiles`; 001 untouched. `apply_migrations` runs 002 once, tracked by `PRAGMA user_version = 2`.
- `apps/relaydesk/src-tauri`: `tunnel_host.rs` — `TunnelRuntime` (spawned `wireproxy` child, active session, kill switch, Smart proxy state): `start_tunnel` refuses honestly when wireproxy is missing / the profile has no stored secret / the kill switch is tripped / the observed exit country differs from expected; `stop_tunnel`; `trip_kill_switch` (kills sidecar, flips tunnel workers to `tunnel_offline`, marks profile `error`); `reset_kill_switch`; `guard_allows` (per-worker pre-flight); `status` (also health-checks the sidecar — a dead SOCKS5 port trips the kill switch on read). 16 new typed commands (profile CRUD, start/stop, status, kill-switch reset/trip, routing, bypass domains, geo-guard status). `dispatch_cmd` + `try_execute_next` run the guard first and fail blocked items with `blocked_kill_switch` / `blocked_tunnel_down` / `blocked_no_profile` / `blocked_geo_guard` instead of injecting. `worker_host.rs` — tunnel workers now open with the live `socks5://127.0.0.1:<port>` proxy URL + tunnel guard script; direct workers get the host-default guard; a tunnel worker whose tunnel is not connected is refused (fail-closed). Setup: tunnel profiles reset to `disconnected` on start, Smart proxy bound on a loopback OS-assigned port and served from startup.
- React shell: new `components/TunnelView.tsx` — Environment card (wireproxy installed/not installed, keychain available/unavailable, Smart proxy port), kill-switch indicator + reset/trip-test buttons, active-session card, profile list with Start/Stop/Set-default/Delete and honest "No secret stored" badges, create-profile form (config validated then discarded — no keychain), per-worker routing (Direct/US Tunnel pills, profile select, Require-US-exit + Block-heavy-media toggles, per-worker geo-guard verdict), Smart bypass domain rules. `App.tsx` — Tunnel view wired to the rail, Add Account now offers Direct/US Tunnel with profile select, composer reports blocked dispatches with the reason. DESIGN.md tokens, emoji-free, Lucide 1.5px, skeleton loading.

Verified 2026-12-11 on this machine:
- `cargo test` (relay-core): 68 passed, 0 failed, 0 warnings — routing, kill switch, geo guard, profile validation, crypto round-trip, SOCKS5 handshake + country probe against loopback test servers, CONNECT proxy direct/tunnel/fail-closed paths, guard scripts, migration 002.
- `npm run build` (tsc + vite): passed, dist 273.94 KB JS / 14.72 KB CSS.
- `cargo check` (Tauri app): passed, 0 warnings.
- `cargo build` (dev): passed in 29.93 s, binary `src-tauri/target/debug/relaydesk` (265,050,528 bytes).
- Runtime: app launched under Xvfb and stayed alive the full 25 s (killed by timeout); only non-fatal libEGL DRI3 warnings (headless software rendering). Created `~/.local/share/com.relaydesk.app/relaydesk.db` with 11 tables / 5 indexes / seed 6/3/4, `user_version = 2`, `secret_state` column present on `tunnel_profiles`, 0 profiles, 0 workers, 0 messages, integrity ok, WAL.

Honestly not yet working / not verified:
- No live tunnel exists on this machine: `wireproxy` is not installed and no OS keychain daemon is available, so every profile is stored with `secret_state = 'missing'` and `start_tunnel` refuses them. A real BYOK tunnel needs Arjuna's own WireGuard config + a wireproxy binary + a working keychain (or a future keychain implementation dropped into `secret_store.rs`).
- The exit-country probe speaks plain HTTP on port 80 (no TLS stack available offline: no rustls/webpki/ring in the cargo cache, crates.io blocked by the proxy). A probe service that redirects to HTTPS yields an unobserved country, which the geo guard treats as a block for geo-locked workers. Starting a tunnel with an unknown exit is allowed only for workers that do not require a US exit.
- No end-to-end relay through a tunnel was tested here (no tunnel, no signed-in accounts). Tunnel-mode dispatch blocking was verified only at the guard-decision level (unit tests) and through the command wiring (`cargo check` + build).
- No visual check of the Tunnel view in the running window (headless VM); no release bundle built.

Toolchain note (M3): the apt dev packages were gone again when M3's `cargo build` ran (`rust-lld: unable to find library -lgdk_pixbuf-2.0`) — the VM had been rebuilt since M2. `apt-get update` (72.8 MB fetched in 12m 6s) + reinstall of `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, `libgdk-pixbuf-2.0-dev` succeeded (job total ~13.5 min), after which the dev build passed. Apt installs live outside the home directory and may not survive a VM replacement.

### M4 — Built-in browser + bridge (P0) — DONE 2026-12-11 (verified, see below)
Multi-tab browser with per-tab network pill, + Bypass Domain, HTTP + WebSocket bridge on 127.0.0.1:47821 (`/api/health`, `/api/pair/exchange`, `/api/devices/revoke`, WebSocket `sync.snapshot` / `chat.send` / `chat.ack` / `chat.message` / `worker.status`), QR pairing, real-time broadcast, and the M2 hardening task: the `worker` capability narrowed to exactly one command.

What was built:
- `crates/relay-core` (pure, unit-tested): `browser.rs` — `browser_tabs` SQLite CRUD (DATABASE.md §3.4, table already in migration 001, so no migration 003 and `user_version` stays 2), URL normalisation (bare host → `https://`, non-`http(s)` rejected), per-tab partition/proxy/guard decisions (US tab without a live tunnel refused, fail-closed; Smart tab needs the Smart proxy port); `bridge.rs` — pairing codes (single-use, 5-minute nonces, 256-bit device tokens, SHA-256 hashes stored, never logged in full), WS message contract (`sync.snapshot`, `chat.send`, `chat.ack`, `chat.message`, `worker.status`), broadcast state with revoke that drops the connection immediately, and a hand-rolled HTTP + RFC 6455 WebSocket server on tokio — **not Axum**: axum/hyper/tungstenite are not in the offline cargo cache and crates.io is blocked, so the server was written on tokio directly; it speaks exactly the endpoints and messages the PRD specifies (`/api/health`, `/api/pair/exchange`, `/api/devices/revoke`), binds loopback only (127.0.0.1:47821, never 0.0.0.0). `queue.rs` — `enqueue_dispatch` gained a `source_device_id` (bridge-originated sends are attributed to the paired device). `worker.rs` — new `init_script_smart()` for Smart-mode tabs. New deps in relay-core `Cargo.toml`: sha2, sha1, base64, rand (all from the local cargo cache).
- `apps/relaydesk/src-tauri`: `browser_host.rs` — tab webviews reusing the M2/M3 `worker_host` patterns (per-mode partitions, show/hide, viewport layout via `set_bounds`, fail-closed guard on open); `bridge_host.rs` — bridge runtime (loopback bind, failure never fails startup), inbound `chat.send` loop, broadcast helpers on dispatch/completion/status-change/kill-switch-trip; `build.rs` — declares the app manifest with all 41 `#[tauri::command]` names so per-command permissions are autogenerated; `lib.rs` — shared `dispatch_text` extracted (desktop composer and bridge inbound loop use the same path), `worker_report_result` now checks the caller webview label (`worker-<account_id>`), 10 browser commands + 4 bridge commands registered, bridge started in `setup`. `capabilities/default.json` — scoped to webview `main`, grants `core:default` + `opener:default` + 40 `allow-<command>` permissions (one per UI-invoked command, hyphens — the autogenerator slugifies underscores), no `worker_report_result`. `capabilities/worker.json` — **narrowed**: grants exactly `allow-worker-report-result`, `webviews: ["worker-*"]`, `local: false`, remote = the five provider URLs. This is also a fix, not just a tightening: in M2/M3 the remote pages could not invoke `worker_report_result` at all (no app ACL manifest existed, so `allowed_commands` had no app-command entry for remote origins); the per-command ACL now makes the intended call possible and nothing else. `Cargo.toml` — tokio added as a direct dependency (the bridge inbound channel crosses the relay-core/Tauri boundary). `gen/schemas/capabilities.json` regenerated by the build and confirms both capabilities exactly.
- React shell: `components/BrowserView.tsx` — tab strip with per-tab network pill (Direct emerald / US Tunnel amber / Smart sky), address bar with back/forward/reload, network-mode cycle button (Ctrl+Shift+U), + Bypass Domain for the active tab's host, Smart bypass rules row with remove, keyboard shortcuts (Ctrl/Cmd+T new tab, Ctrl/Cmd+W close tab), ResizeObserver keeps the native child webview aligned with the viewport div, tabs hidden on leaving the view, US-tab failures shown honestly instead of silently going Direct; `components/PairingView.tsx` — bridge status card (127.0.0.1:port, host ID, paired/connected counts), pairing code + QR (`react-qr-code` 2.2.0 — note: this version exports only the default `QRCode` component, not `QRCodeSVG`; the view uses the default export), copy payload, paired-devices list with Revoke, and an honest empty state (no RelayClient exists yet — M5 — so pairing can only be exercised with a test client, and only from this machine because the bridge binds loopback). `App.tsx` — Browser and Pairing views wired to the rail (M4). `api.ts` — typed browser + bridge API (tabs, viewport, bridge status, pairing code, devices, revoke). DESIGN.md tokens, emoji-free, Lucide 1.5px, skeleton loading.

Verified 2026-12-11 on this machine:
- `cargo test` (relay-core): 86 passed, 0 failed, 0 warnings — 68 from M3 + 18 new (pairing code/nonce single-use + expiry, token hashing, WS accept-key RFC 6455 vector, frame round-trip, live loopback HTTP/WebSocket flow tests, browser mode/partition/proxy decisions, tab CRUD). Two test failures were caught and fixed during the work (pairing alphabet still contained `L` and `% 32` overran a 31-char alphabet; browser mode test violated the `tunnel_profiles` foreign key).
- `npm run build` (tsc + vite): passed, dist JS 316,747 bytes / CSS 17,426 bytes (M3: 273,940 / 14,725). The first build attempt was interrupted by a service restart and the `QRCodeSVG` import failed (v2.2.0 has no such export); both fixed before the passing build.
- `cargo check` (Tauri app): passed, 0 warnings — after fixing three real errors: per-command permission identifiers must use hyphens (`allow-app-health`, not `allow-app_health` with underscores — the autogenerator slugifies `_` → `-`); `LogicalRect` is not the `set_bounds` argument type (it takes `tauri::dpi::Rect` with `Position`/`Size` enums); tokio needed as a direct Tauri dependency.
- `cargo build` (dev): passed in 28.02 s, binary `src-tauri/target/debug/relaydesk` (271,771,784 bytes). Note: the build failed first with `rust-lld: unable to find library -ljavascriptcoregtk-4.1` — the apt dev libs were gone after a VM rebuild; the cell's os-intent replay restored them (all six present, e.g. `libwebkit2gtk-4.1-dev` 2.52.6) and the rebuild then passed with 0 warnings.
- Runtime: app launched under Xvfb and stayed alive the full 90 s timeout (killed by timeout, exit as expected); only non-fatal libEGL DRI3 warnings (headless software rendering). Live bridge checks against the running app (test client, 9/9 passed): `curl http://127.0.0.1:47821/api/health` → `{"hostName":"RelayDesk","ok":true,"version":"0.1.0"}`; `POST /api/pair/exchange` with a seeded code → 200 + 64-char device token + `hostId`; same code again → 401 (single-use); `GET /ws?token=…` → 101 + first frame `sync.snapshot` with the seeded General thread; `chat.send` (`@auto hello from test client`) → `chat.ack` with status `failed: No enabled workers — add an account first` (honest: no workers exist, so dispatch cannot route); `POST /api/devices/revoke` with the token → `{"revoked": true}`; WS with the revoked token → 401. The pairing code for the test was seeded directly into the app DB (SHA-256 hash, exactly as `create_pairing_nonce` stores it) because there is no CLI to invoke the Tauri generate-pairing-code command; the UI button path itself was not exercised. DB `~/.local/share/com.relaydesk.app/relaydesk.db`: 11 tables, `user_version = 2` (no migration 003 — the 001 schema already had `browser_tabs`, `paired_devices`, `pairing_nonces`), seeds 6/3/4, 0 browser tabs, 1 paired device (the revoked test device), 0 messages, integrity ok, WAL.

Honestly not yet working / not verified:
- RelayClient now exists (M5, scaffolded + web build verified), but no real device has paired yet and no real end-to-end bridge session has run. The pairing flow and WebSocket broadcast were exercised by the relay-core loopback tests, a test client against the running app (M4), and the LAN bind check (M5, `ss` showed `LISTEN 198.19.0.2:47821`).
- No live tunnel on this machine (M3 limits unchanged): a US Tunnel tab is refused honestly until a tunnel connects; Smart tabs work only for bypass-matched domains via the Smart proxy once a tunnel is up, otherwise they load Direct for unmatched domains.
- The bridge is loopback-only by default (127.0.0.1:47821). LAN/Wi-Fi reachability was decided in M5: a listen-address option + pairing over LAN with the same single-use token rules, LAN opt-in only with an explicit warning in the UI, loopback stays the safe default.
- No visual check of the Browser/Pairing views in the running window (headless VM); no release bundle built.

Toolchain note (M4): the apt dev packages were gone again when M4's `cargo build` ran (`rust-lld: unable to find library -ljavascriptcoregtk-4.1` etc.) — the VM had been rebuilt since M3. The cell's own os-intent replay held the apt lock for ~9 minutes (its `apt-get update` ran ~7 min) and then restored all six dev libraries by itself (`libwebkit2gtk-4.1-dev` 2.52.6, `libayatana-appindicator3-dev` 0.5.93, `librsvg2-dev`, `patchelf`, `libgdk-pixbuf-2.0-dev`, `libgtk-3-dev`); no manual `apt-get install` was needed this time and the rebuild passed. Apt installs live outside the home directory and may not survive a VM replacement — but the replay now restores them automatically on the next boot.

### M5 — RelayClient + polish (P0/P1) — DONE 2026-12-11 (verified, uploaded to GitHub)
Tauri v2 Mobile app, QR scanner, group chat + quick-mention chips, worker status sheet, native link handoff, cached SQLite, visual element picker, keyboard shortcuts, verification against PRD KPIs (dispatch < 300 ms, tunnel < 500 KB per cycle, cold start < 2.5 s).

- RelayClient (`apps/relayclient`): Tauri v2 Mobile scaffold (identifier `com.relaydesk.client`, window 390×844, `src-tauri` with 13 typed cache/token commands, `capabilities/default.json`, icons copied from desktop) + React 19 app — boot from cache, reconnect with stored token, snapshot → cache hydration, chat.message → cache upsert, worker.status updates, ack → mark synced/failed, offline banner with last-sync time + queued count, thread chips, quick-mention chips + @ autocomplete, link cards via opener plugin, unpair. `PairingScreen` — paste QR payload / manual endpoint+code entry, device name, platform auto-detect; camera scan button shown **disabled** with the reason (`tauri-plugin-barcode-scanner` not in offline cargo cache). `WorkerSheet` — bottom sheet with Ready/Busy counts, queue depth, login-required alert; network route deliberately NOT shown (the bridge does not send it per worker, so it is never invented). Token store: `tokens/<host_id>.token` files with `0600` perms on Unix — documented as a **dev fallback for OS Keychain/Keystore**, not a shipped secret store. `cargo tauri android init` / `ios init` cannot run here (no Android SDK / Xcode), so `gen/` projects do not exist and no .apk/.ipa was built.
- Shared protocol (`packages/shared/src/`): `protocol.ts` (QrPayload, ThreadView, MessageView, WorkerStatusView, BridgeWireMessage, `parseQrPayload` mirroring relay-core, `newClientMsgId`, `normaliseEndpoint`) and `bridgeClient.ts` (`BridgeClient`: endpoint probing via `/api/health`, `pair()`, WebSocket connect, snapshot/chat.message/worker.status/ack handling, ack matching with 30 s timeout, exponential backoff reconnect 1s→30s cap, offline send queue persisted in `localStorage` and replayed on reconnect; a queued send is never shown as delivered before the ack). Node smoke test: **13 passed, 0 failed** (QR parse valid/invalid, pair returns hostId + 64-char token + first reachable endpoint, WS URL shape, snapshot handling, chat.send → ack with serverMsgId, offline queueing + persistence + replay + ack after reconnect).
- relay-core new modules: `lan.rs` (`BridgeBind` Loopback/Lan, `validate_bind_address` — rejects 0.0.0.0, multicast, public IPs; accepts loopback, RFC 1918, CGNAT 100.64/10, link-local, benchmarking 198.18/15; `local_lan_ips()`, `lan_endpoints(port)`, QR payload build/parse v1); `client_cache.rs` (offline cache, DATABASE.md §6 verbatim schema `paired_hosts`/`cached_threads`/`cached_messages` + index: `apply_snapshot`, `queue_pending_message`, `mark_message_synced/failed`, `pending_uploads`, `cache_stats`); `picker.rs` (visual element picker, DESIGN.md §3.5: `PickerStep` Input/Submit/GeneratingIndicator/Message, `build_selector` — id wins, else tag.class:nth-of-type, max 2 classes; overlay script hover highlight `#2563EB`, click → `picker_element_picked`, Esc cancels; `PickerSession` state machine, `save/get_custom_selectors` on `ai_accounts.custom_selectors_json`, corrupt JSON treated as "not calibrated", never an error); `kpi.rs` (`measure_dispatch_latency`, `measure_cold_start`, `tunnel_cycle_bytes` — `measurable: false` without a live tunnel, never zero). `bridge.rs`: `bind_bridge_on(ip, port)` (refuses 0.0.0.0 again as second line of defence); `bind_bridge` wraps it with loopback.
- Desktop (relaydesk): `bridge_host.rs` — LAN mode: `start_bridge` reads `bridge_bind_mode`/`bridge_lan_ip`, binds LAN via `bind_bridge_on`, falls back to loopback on failure and records it; `generate_pairing_code` lists LAN endpoints first, loopback last; new `bridge_bind_settings`, `set_bridge_bind_mode` (validates before persisting, takes effect on next restart — the note says so), `set_setting`, `candidate_lan_endpoints`, `candidate_lan_ips`. Pairing rules unchanged (single-use codes, revoke drops connections). `worker_host.rs` — `start_picker_overlay` / `remove_picker_overlay` (fail honestly when the account view is not open). `lib.rs` — 8 new commands (`bridge_bind_settings_cmd`, `set_bridge_bind_mode_cmd`, `start_picker_cmd`, `picker_status_cmd`, `picker_skip_cmd`, `stop_picker_cmd`, `picker_element_picked` with caller-label check `worker-<account_id>` + step freshness, `save_picker_selectors_cmd`, `get_custom_selectors_cmd`); `build.rs` + `capabilities/default.json` updated (8 `allow-*`); `capabilities/worker.json` now exactly `["allow-worker-report-result", "allow-picker-element-picked"]`. UI: `PairingView` LAN section (mode, endpoints, address picker, Enable LAN / back to loopback, trusted-Wi-Fi-only warning, "applies on restart" notes); `AccountDrawer` "Calibrate selectors" section (picker status polling 1 s while active, start/skip/stop/save, picked selectors in mono, "Open the account view first" when closed); new `ShortcutsModal.tsx` + `CommandPalette.tsx`; `App.tsx` global shortcuts — Cmd/Ctrl+1 chat, +2 browser, +3 tunnel, +4 pairing, Cmd/Ctrl+K palette, `/` focus composer, `?` shortcuts list, Esc closes drawer/palette/modal (ignored while typing except Esc/palette); Settings view is now a real panel (version, DB path, theme, shortcuts button) instead of the stale placeholder.
- Mobile CI: `.github/workflows/mobile.yml`: Android debug APK via setup-java 17 (v5), Android SDK, Rust android targets, `npm ci`, web build check, `npx tauri android init` if `gen/android` is missing, `npx tauri android build --debug`, upload APK artifact (path `apk/universal/debug/*.apk` — Tauri builds the "universal" variant). iOS not included (needs macOS runner + Xcode; add after Android is green). **Fixed 2026-12-11 (commit c59783b):** `setup-android@v3` defaults `packages` to the obsolete `tools` package Google removed, so run #5 failed at "Set up Android SDK" with "Failed to find package 'tools'". Fix (same recipe as KasirHPP android.yml, green since run #30): `packages: ''` + explicit `sdkmanager` install of `platform-tools`, `platforms;android-34`, `build-tools;34.0.0`, `ndk;27.0.12077973` (+ `ANDROID_NDK_HOME`), `npx tauri` instead of `cargo tauri`, setup-java v4 → v5. **Run #6 on c59783b SUCCESS 2026-12-11 (6 mnt 16 dtk) — first green mobile build, artifact `relayclient-debug-apk` 131 MB.** Desktop run #74 on the same head also SUCCESS (8 mnt 34 dtk; ubuntu 7 mnt 5 dtk, windows 8 mnt 10 dtk, macOS 8 mnt 30 dtk). Only non-blocking warnings: Node.js 20 deprecation, macOS arm64 queue-capacity notice.
- Verification (all re-run, exact numbers):
  - `cargo test` relay-core: **106 passed, 0 failed, 0 warnings** (86 M4 + 20 new, incl. the new `lan_bind_serves_health_on_discovered_ip` — binds a discovered LAN IP and asserts `local_addr()` is that IP; the HTTP round-trip over a non-loopback address is NOT exercised in-test because this sandbox blocks outbound TCP to non-loopback addresses — serving is covered by the loopback flow test, same `serve_bridge`).
  - `npm run build` relaydesk: **passed**, dist JS **331,062 bytes** / CSS **18,046 bytes** (M4: 316,747 / 17,426).
  - `npm run build` relayclient: **passed**, dist JS **252,370 bytes** / CSS **13,788 bytes** (after the thread-ref fix; first build 252,267).
  - `cargo check` relaydesk src-tauri: **passed, 0 warnings**. `cargo check` relayclient src-tauri: **passed, 0 warnings** (first attempt failed `gdk-sys` — apt dev libs were gone again after a VM rebuild; `apt-get update` ~12 min + reinstall of the six libs fixed it; one real bug found by the check: `rusqlite` was used in `lib.rs` but not declared in `Cargo.toml` — fixed by adding it).
  - `cargo build` dev relaydesk: **passed in 41.50 s**, binary 273,898,192 bytes.
  - Xvfb run (loopback, fresh DB): app stayed alive, bridge `/api/health` answered 200 `{"hostName":"RelayDesk","ok":true,"version":"0.1.0"}` **1,094 ms after launch**; DB 11 tables, `user_version = 2`, integrity ok, WAL.
  - Xvfb run (LAN mode, `bridge_bind_mode=lan`, `bridge_lan_ip=198.19.0.2`): `ss -tln` showed **`LISTEN 198.19.0.2:47821`** — the LAN bind works end to end at the desktop level. `curl` to that address was blocked by this sandbox's network policy (non-loopback TCP denied), not by the app; loopback correctly refused while in LAN mode. Runtime DB settings were reset to loopback afterwards.
- KPI measurements (PRD):
  - Dispatch latency (relay-core, 50 samples, real `enqueue_dispatch` + `pop_next_pending` on real SQLite): **avg 0.307 ms, min 0.256 ms, max 0.663 ms, p95 0.473 ms — under 300 ms: YES**.
  - Cold start (desktop app, launch → `/api/health` 200): **1,094 ms — under 2.5 s: YES**. DB-only portion (open + migrations + recovery): 5.71 ms.
  - Tunnel traffic per cycle: **NOT MEASURED** — no live tunnel on this machine (wireproxy not installed, no keychain); `tunnel_cycle_bytes` reports `measurable: false`. No number invented.
- Honestly not yet working: no .ipa (no Xcode here — iOS build not in CI yet); the debug APK now exists (mobile run #6, artifact `relayclient-debug-apk` 131 MB) but **no real phone has paired** (QR payload + LAN endpoints verified at the bind level only; the camera scan button is disabled, manual payload entry is the path here); the live element-pick path (clicking an element in a real worker webview) is implemented + plumbed but **untested on this machine** (headless — no open account view to click in); no live tunnel (M3 limits unchanged); no visual check of the new views; desktop release bundles now built in CI (run #76) but unsigned. The `picker_element_picked` command and the picker overlay depend on a signed-in worker webview, same as M2's relay path.
- Delivery Gate (anti-slop, During): **PASS** — direction only from DESIGN.md; no fake stats/demo accounts/demo replies; every not-yet-working path labelled in the UI (camera scan disabled with reason, "Open the account view first", LAN warning + restart note, offline banner with last-sync time); copy plain and specific; no invented KPI numbers (tunnel bytes reported as unmeasured).
- Toolchain note (M5): apt dev libs were gone again when the relayclient `cargo check` ran (VM rebuilt between the relaydesk check at ~08:44 and the relayclient check at ~08:48). `apt-get update` (~12 min) + reinstall of the six libs (`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, `libgtk-3-dev`, `libgdk-pixbuf-2.0-dev`) fixed it. Apt installs live outside the home directory and may not survive a VM replacement.

### UI prototype + reliability — DONE locally 2026-12-17 (upload pending main agent)
Arjuna approved applying the iterated UI prototype plus all reliability
recommendations (paid items pending: macOS notarization/signing).
- UI: Threads always visible (own scroll, ellipsis preview, unread
  badges, create/rename/delete, in-thread search); Workers Pool capped
  45% + collapse with rich cards; no Site drivers in sidebar (Settings
  only); no rail gear (avatar profile menu Profil/Pengaturan/Keluar);
  centered 760px timeline, grouped content-sized bubbles, date
  separators, avatar chips, hover copy, human status labels with raw
  error code in collapsible detail; multiline auto-grow composer;
  header readiness pills + search; working Settings (theme
  Sistem/Terang/Gelap, bridge Loopback/LAN, per-driver stability
  persisted, shortcuts, version/DB, Keamanan, Data export/import,
  notifications, honest update/unsigned notes); local profile gate
  (Register creates local profile, hashed password in app_settings,
  app lock + auto-lock, Keluar = lock screen — never a cloud account);
  5-step Onboarding; Profil page.
- Reliability: migration 005 (dispatch_diagnostics last-20/worker,
  worker_queue.attempt_count, ai_accounts health_*, threads.last_read_at;
  user_version 5, 12 tables); selector health probe (input/message
  selectors, 3-miss debounce or manual check) with "Perlu kalibrasi"
  badge + Kalibrasi ulang; diagnostic history in drawer; auto-retry
  1x on reply_timeout only with diag evidence (composer cleared or
  input not found), attempt marker visible; in-app reply toast +
  unread badges (no OS notification plugin offline); Playwright
  fixtures job in build.yml CI; mobile.yml release signing fixed to
  keystore.properties + Gradle signingConfigs patch
  (.github/scripts/patch-android-signing.py) with apksigner verify
  failing CI on unsigned APK (TAURI_ANDROID_* env vars do not exist).
- Verification (exact): cargo test relay-core 113 passed; Playwright
  4 passed; npm build relaydesk passed (JS 375.80 kB / CSS 21.01 kB);
  npm build relayclient passed (JS 252.65 kB); cargo check desktop +
  client src-tauri passed.
- Honest gaps: OS notifications, camera QR scan, Keychain/Keystore
  token store, auto-update, macOS signing/notarization (paid, pending
  per Arjuna), live BYOK tunnel — plugins/crates unavailable offline
  or paid; labelled in UI. Export/import uses typed paths (no dialog
  plugin offline). Existing installs see Register/Onboarding once
  (no local profile yet); data/workers preserved.
- Delivery Gate (anti-slop, During): PASS.

## Toolchain check (2026-12-10, this machine)

- Node v24.22.1, npm 10.9.4, bun — present.
- Rust / Cargo — INSTALLED 2026-12-10 via rustup (stable, minimal profile): cargo 1.100.1, rustc 1.100.1 (`~/.cargo/bin`, not on default PATH). The M1 blocker is cleared; M1 was built on this machine.
- Python 3 — present.
- Tauri Linux prerequisites — INSTALLED 2026-12-10 via apt: `libwebkit2gtk-4.1-dev` 2.52.6, `libgtk-3-dev`/`gdk-3.0` 3.24.41, `libappindicator3-dev`, `librsvg2-dev`, `patchelf`. Xvfb 21.1.12 was already present (used to run the app headless).
- M1 database groundwork done 2026-12-10: `migrations/001_init.sql` (DATABASE.md §1.3, §3, §4 verbatim) verified against a throwaway DB — 11 tables, 5 indexes, seed 6 site drivers / 3 bypass domains / General thread / 4 settings, integrity ok.

## Open decisions (need Arjuna)

1. Anti-slop mode: **During** — decided by Arjuna 2026-12-10.
2. First build step: **Prototipe UI Relay Chat dulu** — decided by Arjuna 2026-12-10, delivered as a clickable prototype (Delivery Gate PASS).
3. Build machine: **Decided — this workspace.** Arjuna confirmed 2026-12-10 ("Ya, mulai M1 di mesin ini") and M1 was built and verified here. Arjuna's own computer is still needed later for signing in to AI accounts and for macOS/Windows builds.

## Layout

```
apps/relaydesk/        Tauri v2 desktop host (React + Rust)
apps/relayclient/      Tauri v2 Mobile companion
packages/shared/       Shared TS protocol contracts + UI tokens
crates/relay-core/     Shared Rust logic (router, queue, tunnel, bridge)
migrations/            SQLite migrations (001_init.sql from DATABASE.md §3-4)
docs/                  PRD, DESIGN, DATABASE, FLOWCHART, guides (v1.3.0)
```

## 2026-12-18 — Panduan setup tunnel di aplikasi + secret terenkripsi lokal

- Header overlap diperbaiki: tombol expand sidebar (saat sidebar tertutup)
  menimpa judul view; main kini `pl-14` saat sidebar tertutup (semua view).
- Tunnel Manager: bagian "Panduan setup tunnel" (Bahasa Indonesia) dengan
  checklist status live (wireproxy, penyimpanan secret, profil ber-secret,
  tunnel berjalan, negara exit), tombol Periksa ulang (re-probe PATH tanpa
  restart), langkah install wireproxy (brew/releases + salin perintah),
  konfigurasi WireGuard, buat profil, start/verifikasi, routing worker,
  kill switch, dan troubleshooting.
- Penyebab "OS keychain unavailable": crate `keyring` tidak ada di cache
  offline. Fallback jujur: `FileMasterKeyStore` — kunci master acak 32 byte
  di file 0600 folder data aplikasi (`tunnel-master.key`), secret profil
  AES-256-GCM ciphertext di SQLite (`secret_state='stored'`), dilabeli
  "terenkripsi lokal, bukan OS Keychain". Profil lama tanpa secret harus
  dibuat ulang. Plaintext tidak pernah ditulis ke DB/log.
- Verifikasi: cargo test relay-core 115 passed (2 tes baru file store),
  npm build desktop lolos (JS 382,24 kB), cargo check src-tauri bersih.
  Tunnel live dengan wireproxy + .conf asli belum terverifikasi (perlu Mac
  Arjuna). Delivery Gate anti-slop: PASS.

## 2026-12-18 — wireproxy terbundel di aplikasi + info Proton VPN Free

- wireproxy sekarang dibundel sebagai Tauri `externalBin` (`binaries/wireproxy` di tauri.conf.json): pengguna build resmi tidak perlu `brew install wireproxy`. Binary tidak pernah di-commit (`.gitignore` `apps/relaydesk/src-tauri/binaries/`); CI menjalankan `.github/scripts/fetch-wireproxy.py` sebelum tauri build — mengunduh aset resmi windtf/wireproxy **v1.1.3** (repo pindahan dari pufferffish) per OS/arch runner (darwin arm64/amd64, linux amd64, windows amd64), memverifikasi SHA-256 terhadap checksum terpin dari checksums.txt rilis (build gagal bila mismatch), lalu memasangnya dengan nama target-triple Tauri. Matrix CI saat ini satu arch per OS (macos-latest = arm64), jadi bundle macOS x86_64 belum diproduksi walau script mendukungnya.
- Resolusi runtime: direktori terbundel (sebelah executable + resource dir) → path eksplisit → PATH. Status baru `bundled`/`installed`/`not_installed`; checklist panduan menampilkan "terbundel di dalam aplikasi", Langkah 1 jadi otomatis dengan catatan fallback brew hanya untuk build dev, atribusi lisensi ISC wireproxy (© Tsz Fung Wong) di footer panduan, catatan xattr -cr mencakup binary terbundel. Periksa ulang me-re-probe bundled + PATH.
- Langkah 2 panduan kini merekomendasikan Proton VPN Free (akun gratis boleh unduh .conf WireGuard; pilih manual server US-FREE#… agar exit terkunci US, bukan rekomendasi otomatis; 1 koneksi; PrivateKey seperti password; server Free bisa berotasi; Windscribe Free tidak bisa generate config WireGuard).
- Verifikasi lokal: script fetch dijalankan nyata di VM (linux amd64, checksum cocok, binary 10.363.042 byte, `--help` jalan); cargo test relay-core **116 passed** (tes baru resolusi bundled > PATH + fallback); npm build desktop lolos (JS 383,93 kB); cargo check src-tauri bersih; YAML build.yml valid. Playwright tidak disentuh.
- Gap jujur: kehadiran binary di dalam artefak .dmg/.msi/.AppImage hanya terbukti oleh run CI + retest Mac Arjuna. `cargo check`/build lokal tanpa file binaries/ gagal di build.rs Tauri (externalBin wajib ada) — dev lokal jalankan `python3 .github/scripts/fetch-wireproxy.py` sekali; fallback PATH tetap berlaku runtime bila binary terbundel tidak executable.

## 2026-12-18 — Fix CI: fetch wireproxy sebelum Rust tests

- Build RelayDesk run #156–#163 gagal di step Rust tests: build script
  Tauri mewajibkan file sidecar `binaries/wireproxy-<triple>` ada saat
  src-tauri dikompilasi, tetapi step "Fetch bundled wireproxy sidecar"
  berada setelah Rust tests sehingga ter-skip dan file belum ada.
- Fix: step fetch dipindah ke urutan kedua di job test-and-build, tepat
  setelah checkout dan sebelum semua step cargo (Rust tests, Build Tauri
  app). Verifikasi checksum SHA-256 di script tidak berubah; job
  playwright-relay tidak disentuh. YAML tervalidasi (python yaml).

## 2026-12-21 — Tunnel Manager disederhanakan: upload .conf

- Pembuatan profil: jalur utama upload file .conf (klik/seret, dibaca lokal
  di frontend), validasi struktur client-side, nama otomatis dari nama file
  (mis. WireGuard_Conf-US-FREE-113.conf -> US-FREE-113), tebakan negara dari
  awalan nama (US-FREE -> US, dapat diedit), port default 25344, Default US
  tunnel otomatis untuk US. Ringkasan tampil tanpa secret (endpoint, address,
  DNS). File tidak valid ditolak dengan pesan Indonesia. Input manual
  (tempel teks + protokol) tetap ada sebagai opsi collapsible. Backend
  create-profile dan enkripsi secret lokal tidak berubah; isi file tidak
  pernah di-log.
- Panduan diringkas: tutorial instalasi wireproxy dihapus (terbundel, satu
  baris status). Fokus 4 langkah: ambil .conf Proton VPN Free (pilih manual
  US-FREE), upload di sini, Start + verifikasi exit US fail-closed, arahkan
  worker + prompt tes. Troubleshooting singkat.
- Verifikasi: cargo test relay-core lolos, npm build desktop lolos, cargo
  check src-tauri bersih. Tunnel live tetap perlu retest Mac Arjuna dengan
  .conf-nya.

## 2026-12-21 — Fix tunnel start: race hapus config ephemeral
- Gejala live Mac Arjuna: profil US-FREE-113 tersimpan, Start -> "wireproxy
  started but its SOCKS5 port never answered", profil Error.
- Akar masalah terbukti reproduksi lokal dgn binary terbundel + config
  sintetis bentuk Proton: `spawn_wireproxy` menghapus file config ephemeral
  seketika setelah `spawn()` kembali, sebelum wireproxy membacanya; proses
  exit `open <conf>: no such file or directory`, port tidak pernah bind.
  Format config sendiri valid (`-n` Config OK) dan SOCKS5 bind walau peer
  tidak terjangkau.
- Fix: config dipertahankan sampai SOCKS5 menjawab / startup gagal
  (`SpawnedWireproxy::wait_ready`, hapus config di semua outcome; hapus
  setelah bind terverifikasi aman), deteksi child exit dini, stderr wireproxy
  ditangkap bounded 20 baris + redaksi token kunci >=40 char dan ditampilkan
  di error Start. Fail-closed tetap.
- Tes baru: config bentuk Proton utuh + [Socks5] sekali, redaksi log,
  wait_ready early-exit menampilkan stderr + config terhapus.
- Verifikasi: cargo test relay-core 119 passed, npm build desktop lolos,
  cargo check src-tauri bersih. Retest Mac: Start profil US-FREE-113, exit
  US terverifikasi, worker US Tunnel prompt tes. Catatan: probe exit-country
  masih HTTP polos; bila ipinfo redirect, country unknown dan geo guard
  memblokir worker require-US (fail-closed) — tahap berikutnya bila muncul.

## 2026-12-22 — Exit-country probe retry + multi-endpoint

- Mac build #170: wireproxy started, single-shot ipinfo probe failed
  ("could not reach ipinfo.io"). Root-cause candidates proven/tested:
  SOCKS port answering != WireGuard handshake complete; probe was
  single-shot 5s racing handshake retransmits + in-tunnel DNS.
- Live test on the dev VM with Arjuna's Proton conf (authorized,
  secret never printed/copied): SOCKS up in 0.4s, all tunnel probes
  timed out, wireproxy log shows handshake initiation blocked by the
  VM sandbox itself (`sendmmsg: operation not permitted`) — VM UDP
  egress limit, not a conf/app verdict. Derived conf + log deleted.
- Plain-HTTP endpoint check (direct): ipinfo.io/country,
  ip-api.com/line/?fields=countryCode, ifconfig.co/country-iso all
  answer bare code on port 80; ipinfo also observed HTTP 429
  rate-limit JSON; api.country.is redirects to HTTPS (excluded).
- Fix: probe retries across the 3 endpoints for 20s, remote DNS via
  SOCKS5 domain CONNECT (already), ExitProbe.detail distinguishes
  handshake/no-route timeout vs HTTP-without-country; tunnel_host
  error surfaces detail. Fail-closed geo guard unchanged.
- Verify: cargo test relay-core 120 passed (1 new retry test; one
  parallel ephemeral-conf filename flake on first run, green rerun),
  npm build desktop pass, cargo check src-tauri clean. Mac retest
  decides live US exit.

## 2026-12-26 — Session isolation fix + tunnel auto-connect + auto display name

Arjuna report: two Muse workers shared one login session — creating
@muse_2 showed @muse_1's account, and after logging in as the second
account, @muse_1 also became the second account (Luna replied to
@muse_1). Root cause proven from Tauri 2.13 / wry source:
`WebviewBuilder::data_directory` does not isolate website data on
macOS — WKWebView falls back to `WKWebsiteDataStore.defaultDataStore`
unless a profile/data-store identifier is set (macOS 14+). All worker
(and browser-tab) webviews shared one cookie store.

- Fix: `relay_core::profile_identifier(seed)` — deterministic
  SHA-256-derived UUIDv5-shaped 16 bytes. Worker webviews use
  `.profile_identifier(profile_identifier(account_id))`, browser tabs
  one identifier per network-mode partition. `data_directory` kept
  for Linux; Windows gets a WebView2 named profile. Migration
  consequence: sessions in the old shared store do not split or
  migrate — **each existing account must sign in once more** in its
  own account view; after that sessions are truly separate. UI copy
  in Add Account says so.
- Tunnel auto-connect (Arjuna request): default ON, toggle in Tunnel
  Manager (`tunnel_auto_connect` setting). At startup a background
  thread starts the default profile with a stored secret (fallback:
  first stored-secret profile) on a second WAL connection so the UI
  never blocks on the exit probe. Kill switch starts disarmed every
  launch, so auto-connect runs once at startup only; tripping it
  later never auto-restarts. Failure surfaces in Tunnel status
  (`auto_connect_error`), fail-closed unchanged, manual Start still
  works. `start_tunnel` is already idempotent for the same profile.
- Auto display name: Add Account / onboarding display name is now
  optional. Migration 006 `display_name_source`
  (manual/auto/pending); empty = pending. The login probe extracts
  the agent/account name from the signed-in page (agent/profile-name
  selectors, aria-label patterns, title patterns; generic product
  words rejected, honest null when unsure) and fills pending/auto
  names only — a manually typed name is never overwritten. Workers
  Pool falls back to alias until extracted.

Verification: cargo test relay-core 122 passed (new: profile
identifier stable+distinct, auto display name never overwrites
manual, migration version 6); Playwright relay fixtures 4 passed;
desktop npm build passed; cargo check src-tauri clean. Live proof
needs Arjuna's Mac: sign in @muse_1 and @muse_2 separately (once
each), confirm replies come from the right agent, restart app and
confirm tunnel auto-connects, add a worker without display name and
confirm it fills after sign-in.
