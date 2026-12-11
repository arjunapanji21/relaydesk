//! Shared Rust logic for RelayDesk (M1 + M2).
//!
//! M1 owns the SQLite database: opening it with the DATABASE.md §1.3
//! pragmas, applying `migrations/001_init.sql` verbatim, crash recovery
//! per DATABASE.md §7, and the read queries the Tauri commands expose.
//!
//! M2 adds the relay engine as pure, unit-testable logic (no webview
//! dependency in this crate):
//! * `router` — @mention parsing and @alias / @auto / @all resolution
//!   (DESIGN.md §3.1).
//! * `queue` — the persistent per-worker FIFO in `worker_queue`
//!   (DATABASE.md §3.3, FLOWCHART.md §3, max concurrency 1).
//! * `completion` — hybrid completion detection (streaming indicator +
//!   text-stability debounce) and URL extraction (DESIGN.md §3.4).
//! * `worker` — partition directories and the JavaScript a worker webview
//!   runs: pre-load guard, prompt injection, completion observer
//!   (DESIGN.md §2.1, §2.4, §3.4).
//!
//! No tunnel, no bridge here — those are M3–M4.

pub mod completion;
pub mod db;
pub mod queue;
pub mod router;
pub mod types;
pub mod util;
pub mod worker;

pub use completion::{extract_urls_from_hrefs, extract_urls_from_text, merge_extracted_urls, CompletionTracker, Observation};
pub use db::{
    apply_migrations, count_rows, crash_recovery, get_driver_detail, get_worker,
    insert_worker, list_messages, list_site_drivers, list_threads, list_worker_infos,
    list_workers, open_db, update_worker_status,
};
pub use queue::{
    complete_queue_item, enqueue_dispatch, fail_queue_item, list_queue, pop_next_pending,
    queue_depth,
};
pub use router::{parse_mention, resolve_targets, ParsedMention, RouteError, Target, WorkerInfo};
pub use types::{ExtractedUrl, Message, QueueItem, SiteDriver, SiteDriverDetail, Thread, Worker};
pub use util::{new_id, now_ms};
pub use worker::{init_script, inject_script, observer_script, partition_dir};
