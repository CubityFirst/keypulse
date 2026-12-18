-- How the user's keyboard is drawn on their dashboard and public heatmap. Display only: the app
-- still records physical keys. Values are checked in code (see SHAPES and LEGENDS in keyboard.ts).
ALTER TABLE users ADD COLUMN keyboard_shape TEXT NOT NULL DEFAULT 'ansi';    -- ansi | iso | ansi_split | iso_split
ALTER TABLE users ADD COLUMN keyboard_legend TEXT NOT NULL DEFAULT 'qwerty'; -- qwerty | dvorak | colemak | azerty | qwertz
