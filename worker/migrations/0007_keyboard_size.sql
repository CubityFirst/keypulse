-- Full-size or tenkeyless (TKL, no numpad) heatmaps. Display only, like 0005: TKL boards just never
-- send numpad codes. Safe to apply before the Worker that reads it: older code never selects it, and
-- the default keeps every existing user on the full-size board. Values are checked in code (SIZES).
ALTER TABLE users ADD COLUMN keyboard_size TEXT NOT NULL DEFAULT 'full'; -- full | tkl
