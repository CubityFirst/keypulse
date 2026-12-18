-- One-time codes for the desktop app's browser sign-in (loopback redirect + PKCE).
CREATE TABLE app_codes (
	code_hash      TEXT PRIMARY KEY,           -- SHA-256 of the code; the code itself is never stored
	user_sub       TEXT NOT NULL REFERENCES users(sub) ON DELETE CASCADE,
	code_challenge TEXT NOT NULL,
	redirect_uri   TEXT NOT NULL,
	device_name    TEXT NOT NULL,
	device_id      TEXT,
	created_at     INTEGER NOT NULL,
	expires_at     INTEGER NOT NULL
);
CREATE INDEX app_codes_user ON app_codes(user_sub);
CREATE INDEX app_codes_expiry ON app_codes(expires_at);

-- Which install a token belongs to (set for tokens minted through the app sign-in).
ALTER TABLE upload_tokens ADD COLUMN device_id TEXT;
