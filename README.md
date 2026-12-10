# RelayDesk & RelayClient

Local-first multi-agent web-relay portal (Tauri v2, spec v1.3.0).

RelayDesk is a desktop host that connects directly to the official web chat
interfaces of multiple AI providers (Muse, Claude, ChatGPT, Gemini,
Perplexity, and custom web agents) inside isolated browser session partitions.
It unifies all logged-in accounts into a single `@mention`-driven group chat,
routes geo-restricted accounts through an embedded per-session `wireproxy`
US tunnel without a system-wide VPN, and hosts a local bridge server for the
mobile companion. RelayClient is a thin iOS / Android companion that dispatches
`@mention` prompts remotely over LAN or Tailscale.

100% of AI computation runs on the upstream providers' cloud servers.
RelayDesk and RelayClient are a text-only portal: plain-text prompts out,
text replies and cloud links back. No local AI inference, no local video
rendering.

## Status

M1 done and verified on 2026-12-10: Tauri v2 core shell + SQLite database
(11 tables, seed data), React shell following DESIGN.md. See
[PROJECT_PLAN.md](PROJECT_PLAN.md) for milestones M0–M5.

## Layout

```
apps/relaydesk/        Tauri v2 desktop host (React + Rust)
apps/relayclient/      Tauri v2 Mobile companion (planned, M5)
packages/shared/       Shared TS protocol contracts + UI tokens
crates/relay-core/     Shared Rust logic (router, queue, tunnel, bridge)
migrations/            SQLite migrations (001_init.sql from DATABASE.md)
docs/                  PRD, DESIGN, DATABASE, FLOWCHART, guides (v1.3.0)
```

## Build

Prerequisites: Rust (stable), Node 24+, and the Tauri system dependencies
for your OS (see the Tauri v2 prerequisites).

```sh
cd apps/relaydesk
npm install
npm run build
cargo test -p relay-core
cargo tauri dev
```

GitHub Actions builds the app on push to `main` (see
`.github/workflows/build.yml`).

## Design

DESIGN.md in `docs/` is the mandatory design direction: Inter 14px,
JetBrains Mono for aliases and addresses, accent `#2563EB`, emoji-free,
Lucide icons. UI work follows the anti-slop skill in During mode, closed
with a PASS/FAIL Delivery Gate report.
