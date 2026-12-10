//! Shared Rust logic for RelayDesk (M1).
//!
//! Owns the SQLite database: opening it with the DATABASE.md §1.3 pragmas,
//! applying `migrations/001_init.sql` verbatim, crash recovery per
//! DATABASE.md §7, and the read queries the M1 Tauri commands expose.
//! No worker webviews, no tunnel, no bridge here — those are M2–M4.

pub mod db;
pub mod types;

pub use db::{apply_migrations, crash_recovery, list_site_drivers, list_threads, list_workers, open_db};
pub use types::{SiteDriver, Thread, Worker};
