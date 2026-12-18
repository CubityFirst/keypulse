-- Keypresses per app (executable name). The desktop app only sends these after the user turns on
-- "Track which apps you type in"; only the signed-in owner ever sees them.
ALTER TABLE batches ADD COLUMN apps TEXT;      -- JSON {app: count}, normalised; NULL when the batch had none

-- Per-UTC-day, per-app totals, like `daily`. A batch counts toward the day it ended.
CREATE TABLE app_daily (
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	device_id      TEXT NOT NULL,
	day            TEXT NOT NULL,              -- YYYY-MM-DD (UTC)
	app            TEXT NOT NULL,              -- lowercase executable name, e.g. code.exe
	keys           INTEGER NOT NULL,
	PRIMARY KEY (user_sub, device_id, day, app)
);
CREATE INDEX app_daily_user_day ON app_daily(user_sub, day);
