# RelayDesk & RelayClient — Project Plan

Source of truth: `docs/` — PRD v1.2.0, DESIGN / DATABASE / FLOWCHART / guides v1.3.0 (Tauri v2 Unified Stack).
Status: started 2026-12-10. Specs read in full. M0 done. M1 done 2026-12-10 (verified, see M1 section). UI prototype delivered earlier (Delivery Gate PASS).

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

GitHub upload — repo dibuat ulang 2026-12-11 01:18 WIB (Arjuna: "Lanjut saja langsung"): repo lama (25 commit, ada upload double) dihapus, repo baru https://github.com/arjunapanji21/relaydesk dibuat kosong lalu di-upload ulang 62 file (46 teks + 16 ikon) dalam 17 commit, semua berpesan "M1: Tauri v2 core shell + SQLite database", tanpa duplikat. Head `f147a3c` (migrations). Terverifikasi lewat konektor: 17 commit, file kunci ada (App.tsx, icons/32x32.png, build.yml, db.rs, 001_init.sql, DESIGN.md). Catatan: upload 1 commit tidak bisa lewat web GitHub — halaman Upload files meratakan semua file ke root, jadi dipakai 1 commit per direktori. Run Actions untuk commit-commit awal gagal karena file belum lengkap saat itu; run untuk head commit yang menentukan. GitHub Actions run #16 untuk head f147a3c BERHASIL 2026-12-11 01:26 WIB (8 mnt 45 dtk): ubuntu, macOS, dan Windows semua lolos — build Tauri M1 lolos di ketiga OS. Tidak ada artifacts yang dihasilkan run ini; hanya peringatan non-fatal (deprecation Node.js 20, antrean kapasitas arm64 di macOS).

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

### M3 — Split-tunnel + guards (P0)
`wireproxy` sidecar manager, BYOK tunnel profiles (AES-256-GCM, OS keychain), per-account/per-tab routing, fail-closed kill switch, pre-flight US geo guard, timezone/locale/WebRTC/media blockers, Smart Auto-Bypass Rust CONNECT proxy.

### M4 — Built-in browser + bridge (P0)
Multi-tab browser with per-tab network pill, + Bypass Domain, Axum bridge (`/api/health`, `/api/pair/exchange`, `/api/devices/revoke`, WebSocket `sync.snapshot` / `chat.send` / `chat.ack` / `chat.message` / `worker.status`), QR pairing, real-time broadcast.

### M5 — RelayClient + polish (P0/P1)
Tauri v2 Mobile app, QR scanner, group chat + quick-mention chips, worker status sheet, native link handoff, cached SQLite, visual element picker, keyboard shortcuts, verification against PRD KPIs (dispatch < 300 ms, tunnel < 500 KB per cycle, cold start < 2.5 s).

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
