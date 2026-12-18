-- Cursor for IdentityService.listDeletedUsers polling, and per-session standing checks.
CREATE TABLE meta (
	key            TEXT PRIMARY KEY,
	value          TEXT NOT NULL
);

ALTER TABLE sessions ADD COLUMN checked_at INTEGER NOT NULL DEFAULT 0;
