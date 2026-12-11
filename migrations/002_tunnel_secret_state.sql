-- Migration 002 — M3 split-tunnel support (DATABASE.md §3.1).
-- The 001 schema already defines tunnel_profiles, smart_bypass_domains
-- and browser_tabs; this migration only records whether a profile
-- actually has a stored secret, so the app can refuse to start a
-- secret-less tunnel honestly instead of pretending one exists.
-- secret_state: 'missing' = profile stored without its secret (no OS
-- keychain available — see relay-core secret_store.rs); 'stored' = an
-- AES-256-GCM encrypted blob is present in encrypted_config_blob.
ALTER TABLE tunnel_profiles ADD COLUMN secret_state TEXT NOT NULL DEFAULT 'missing'
    CHECK (secret_state IN ('missing', 'stored'));
