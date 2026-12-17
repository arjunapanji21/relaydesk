-- 2026-12-17: reliability + local profile support.
-- dispatch_diagnostics: last-20 injection diagnostics per worker.
-- worker_queue.attempt_count: visible auto-retry marker (max 1 retry).
-- ai_accounts health_*: selector health-check state for the
-- "Perlu kalibrasi" badge. threads.last_read_at: unread badges.
CREATE TABLE IF NOT EXISTS dispatch_diagnostics (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES ai_accounts(id),
  queue_id TEXT NOT NULL,
  input_found INTEGER NOT NULL DEFAULT 0,
  submit_action TEXT NOT NULL,
  composer_cleared INTEGER NOT NULL DEFAULT 0,
  detail TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_diag_account_created
  ON dispatch_diagnostics(account_id, created_at DESC);
ALTER TABLE worker_queue ADD COLUMN attempt_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE ai_accounts ADD COLUMN health_status TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE ai_accounts ADD COLUMN health_detail TEXT;
ALTER TABLE ai_accounts ADD COLUMN health_checked_at INTEGER;
ALTER TABLE threads ADD COLUMN last_read_at INTEGER NOT NULL DEFAULT 0;
