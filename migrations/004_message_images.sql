-- 004: images relayed from AI replies (2026-12-17). The observer
-- collects <img> sources from the reply bubble; they are stored as a
-- JSON array of URLs (http/https or data:image) so the relay chat
-- can render the picture, not just its caption.
ALTER TABLE messages ADD COLUMN images_json TEXT NOT NULL DEFAULT '[]';
