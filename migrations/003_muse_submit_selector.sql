-- Migration 003 — Muse driver submit selector (2026-12-14 real-device fix).
--
-- The 001 seed left the Muse driver's submit_selector NULL, so prompt
-- injection fell back to synthetic Enter key events only, which the
-- provider composer apparently ignores — prompts never reached the
-- chat and jobs completed with empty replies. Give the driver the
-- common send-button aria-label candidates so injection clicks the
-- real button; Enter remains the fallback when none match. Only the
-- untouched builtin row is updated (submit_selector still NULL), so a
-- hand-edited driver is never clobbered. Exact muse.ai selectors
-- still await DOM inspection on the owner's machine; the visual
-- element picker (DESIGN.md §3.5) can calibrate per account meanwhile.
UPDATE site_drivers
SET submit_selector = 'button[aria-label*="Send" i], button[aria-label*="Kirim" i]',
    updated_at = unixepoch() * 1000
WHERE id = 'muse' AND is_builtin = 1 AND submit_selector IS NULL;
