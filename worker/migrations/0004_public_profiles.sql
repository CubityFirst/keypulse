-- Opt-in public profiles at /@handle. Columns live on users so the sign-in upsert
-- (which only sets identity columns) preserves them and account deletion removes them.
ALTER TABLE users ADD COLUMN handle TEXT;                                      -- ^[a-z0-9_]{3,30}$, stored lowercase
ALTER TABLE users ADD COLUMN profile_visibility TEXT NOT NULL DEFAULT 'private'; -- private | counts | heatmap
ALTER TABLE users ADD COLUMN handle_changed_at INTEGER;                        -- last rename, for the 24h limit
ALTER TABLE users ADD COLUMN standing_ok INTEGER;                              -- cached IdentityService standing (1/0)
ALTER TABLE users ADD COLUMN standing_checked_at INTEGER;
CREATE UNIQUE INDEX users_handle ON users(handle);
