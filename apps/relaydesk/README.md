# RelayDesk (desktop host)

Tauri v2 desktop app — React 19 + TypeScript + Vite + Tailwind frontend,
Rust backend with an embedded SQLite database (`rusqlite`, WAL).

M1 scope: core shell + database only. No worker webviews, no tunnel, no
bridge — those arrive in M2–M4.

## Develop

```sh
npm install
npm run tauri dev
```

## Build

```sh
npm run build        # frontend only (tsc + vite)
npm run tauri build  # full desktop build (needs the Tauri Linux
                     # prerequisites, including webkit2gtk dev packages)
```

The database lives in the app data dir as `relaydesk.db`. It is created on
first launch from `../../migrations/001_init.sql`; startup also runs the
DATABASE.md §7 crash recovery (stuck `running` queue rows back to `pending`,
`busy` workers back to `sleeping`).
