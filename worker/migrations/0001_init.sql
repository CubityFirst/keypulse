-- keypulse schema. Every row of user data is scoped by user_sub (the OIDC `sub`).

CREATE TABLE users (
	sub            TEXT PRIMARY KEY,
	email          TEXT,
	name           TEXT,
	picture        TEXT,
	roles          TEXT NOT NULL DEFAULT '[]', -- JSON array, refreshed at every sign-in
	groups         TEXT NOT NULL DEFAULT '[]', -- JSON array, refreshed at every sign-in
	claims         TEXT NOT NULL DEFAULT '{}', -- verified id_token claims from the last sign-in
	created_at     INTEGER NOT NULL,
	last_login_at  INTEGER NOT NULL
);

-- In-flight sign-ins: state/nonce/PKCE verifier, referenced by a short-lived cookie.
CREATE TABLE auth_flows (
	id             TEXT PRIMARY KEY,
	state          TEXT NOT NULL,
	nonce          TEXT NOT NULL,
	code_verifier  TEXT NOT NULL,
	return_to      TEXT NOT NULL,
	created_at     INTEGER NOT NULL
);

CREATE TABLE sessions (
	id_hash        TEXT PRIMARY KEY,           -- SHA-256 of the cookie value
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	id_token       TEXT NOT NULL,              -- kept only as id_token_hint for sign-out
	created_at     INTEGER NOT NULL,
	expires_at     INTEGER NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_sub);
CREATE INDEX sessions_expiry ON sessions(expires_at);

-- Upload tokens the desktop app sends as `Authorization: Bearer kp_…`.
CREATE TABLE upload_tokens (
	id             TEXT PRIMARY KEY,
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	label          TEXT NOT NULL,
	token_hash     TEXT NOT NULL UNIQUE,       -- SHA-256 of the token; the token itself is never stored
	hint           TEXT NOT NULL,              -- last 4 chars, for display
	created_at     INTEGER NOT NULL,
	last_used_at   INTEGER,
	revoked_at     INTEGER
);
CREATE INDEX upload_tokens_user ON upload_tokens(user_sub);

CREATE TABLE batches (
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	id             TEXT NOT NULL,              -- client idempotency key
	device_id      TEXT NOT NULL,
	token_id       TEXT,
	app_version    TEXT NOT NULL,
	reason         TEXT NOT NULL,
	started_at     INTEGER NOT NULL,
	ended_at       INTEGER NOT NULL,
	received_at    INTEGER NOT NULL,
	ingest_nonce   TEXT NOT NULL,              -- lets aggregate updates run only for the insert that created the row
	keys_total     INTEGER NOT NULL,
	keys           TEXT NOT NULL,              -- JSON {code: count}, normalised
	m_left         INTEGER NOT NULL,
	m_right        INTEGER NOT NULL,
	m_middle       INTEGER NOT NULL,
	m_back         INTEGER NOT NULL,
	m_forward      INTEGER NOT NULL,
	m_wheel        INTEGER NOT NULL,
	m_hwheel       INTEGER NOT NULL,
	m_distance_px  INTEGER NOT NULL,
	PRIMARY KEY (user_sub, id)
);
CREATE INDEX batches_user_time ON batches(user_sub, ended_at);

CREATE TABLE devices (
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	device_id      TEXT NOT NULL,
	name           TEXT NOT NULL,
	app_version    TEXT NOT NULL,
	first_seen_at  INTEGER NOT NULL,
	last_seen_at   INTEGER NOT NULL,
	keys_total     INTEGER NOT NULL DEFAULT 0,
	batches        INTEGER NOT NULL DEFAULT 0,
	PRIMARY KEY (user_sub, device_id)
);

-- Per-key totals for heatmaps.
CREATE TABLE key_totals (
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	device_id      TEXT NOT NULL,
	code           TEXT NOT NULL,
	count          INTEGER NOT NULL,
	PRIMARY KEY (user_sub, device_id, code)
);

-- Per-UTC-day totals for the timeline. A batch counts toward the day it ended.
CREATE TABLE daily (
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	device_id      TEXT NOT NULL,
	day            TEXT NOT NULL,              -- YYYY-MM-DD (UTC)
	keys           INTEGER NOT NULL DEFAULT 0,
	clicks         INTEGER NOT NULL DEFAULT 0,
	scroll         INTEGER NOT NULL DEFAULT 0,
	distance_px    INTEGER NOT NULL DEFAULT 0,
	PRIMARY KEY (user_sub, device_id, day)
);
CREATE INDEX daily_user_day ON daily(user_sub, day);
