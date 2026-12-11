# RelayClient — thin mobile companion for RelayDesk (M5)

Tauri v2 Mobile app (iOS 16+, Android 10+). Thin client only, per PRD §4:
no embedded AI webviews, no mobile VPN. It talks to the RelayDesk
bridge (M4) over HTTP + WebSocket: QR/manual pairing, `sync.snapshot`
on connect, `chat.send` / `chat.ack`, `worker.status`, and a local
SQLite cache (`relayclient_cache.db`, DATABASE.md §6) so recent history
is readable offline — always labelled with the last-sync time.

## What works here (this machine)

- `npm run build` — web build (tsc + vite). Verified.
- `cargo check` in `src-tauri` — Rust side (cache + token store).
- The shared bridge client (`packages/shared/src/bridgeClient.ts`) is
  covered by the node smoke test in `packages/shared/test/` (13 checks:
  pairing, snapshot, ack matching, offline queue + replay).
- The desktop bridge accepts a RelayClient pairing from a test client
  (M4 verification, 9/9 live checks). No real phone has paired yet.

## What does NOT work here (honest limits)

- **No Android SDK / Xcode on this machine**, so `cargo tauri android
  init` / `cargo tauri ios init` cannot run and no `.apk` / `.ipa`
  was built. The `src-tauri/gen/android` and `gen/apple` projects do
  not exist yet.
- **Camera QR scan is disabled in the UI** — `tauri-plugin-barcode-scanner`
  is not in the offline cargo/npm cache. Pairing works via pasting the
  QR payload JSON or manual endpoint + code entry (same exchange).
- **Device token storage is a `0600` file** (`tokens/<host_id>.token`
  under the app data dir), not the OS Keychain / Keystore — there is no
  `keyring` crate in the offline cargo cache. Replace it with the
  platform keychain/keystore binding before shipping a device build.
- **No visual check** of the mobile screens (headless VM, no device).

## First device build (on a machine with the SDKs)

```sh
# Android (needs JDK 17 + Android SDK + Rust android targets)
cd apps/relayclient
cargo tauri android init
cargo tauri android dev        # or: cargo tauri android build --debug

# iOS (needs Xcode on macOS)
cargo tauri ios init
cargo tauri ios dev            # or: cargo tauri ios build
```

The mobile CI workflow (`.github/workflows/mobile.yml`) runs
`android init` + the debug APK build on GitHub Actions. It has not
been run on a runner yet — treat its first run as a verification step,
not as a proven build.

## Screens

- **Pairing** — paste QR payload / manual entry, device name, platform.
- **Group chat** — cached timeline + live events, quick-mention chips
  (`@auto`, `@all`, worker aliases), `@` autocomplete, offline banner
  with last-sync time and queued-send count.
- **Worker status sheet** — live Ready/Busy/queue depth, login-required
  alert (the phone cannot sign a desktop account in).
- **Link cards** — extracted Drive/YouTube links open natively via
  `tauri-plugin-opener` (PRD FR-MOBILE-05).
