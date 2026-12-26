-- 2026-12-26: display name provenance. 'manual' = typed by the user
-- (never overwritten), 'auto' = extracted from the signed-in provider
-- page, 'pending' = empty, waiting for auto extraction after sign-in.
ALTER TABLE ai_accounts ADD COLUMN display_name_source TEXT NOT NULL DEFAULT 'manual';
UPDATE ai_accounts SET display_name_source = 'pending' WHERE trim(display_name) = '';
