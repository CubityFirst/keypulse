<p align="center">
  <img src="assets/readme-banner.png" alt="keypulse" width="100%">
</p>

keypulse is a small monochrome desktop app, built with [Rune](https://github.com/anomalyco/rune), that counts your keypresses, mouse clicks, scroll and pointer travel. Keys on the on-screen keyboard light up as you press them and fade out when you let go. It lives in the system tray, and every **50,000 keypresses** or **6 hours** (both adjustable) it uploads the counts to [keypulse.cubityfir.st](https://keypulse.cubityfir.st).

By default it records counts only: how many times each key was pressed, by physical position. It doesn't record which characters you typed, in what order, or when. Two opt-in settings go further, and their data never leaves your computer: **Advanced tracking** counts words and phrases, and **Count keyboard shortcuts** counts which keys were pressed together, such as Ctrl+C.

Download the latest build from [Releases](https://github.com/CubityFirst/keypulse/releases/latest). Windows only for now.

## Features

- **Live keyboard and mouse** that glow as you use them, with lifetime totals and mouse travel as a distance, assuming a typical display of 110 pixels per inch.
- **Keyboard heatmap** that shades each key and mouse button by how much you used it **today**, **yesterday**, in the last **week** (7 days) or **month** (30 days), over **all** time, or between two **custom** dates. Counts per day are kept in `days.json` from the first time this version runs; All uses the lifetime totals, which go back further. Hover a key to see its count. The button beside the dates picks the website's **colours** (Grayscale, Viridis, Magma, Inferno, Plasma or Cividis) and **scale** (square root, linear or log); the choice is saved in `config.json`.
- **Trends**: a chart of your keys, clicks, scroll or mouse travel over the last week, month, 3 months or year, all the days kept, or between two dates, with the total, average day, best day and your streak of days in a row. Longer ranges group days by week, then month. It uses the counts per day in `days.json`, so it starts when they do.
- **Click and hover heatmaps** for every display on the **Screen** page, laid out the way your monitors are arranged, with a Clicks / Hover switch under them. **Save image** saves the one showing as a full-size PNG, a pixel for every screen pixel, of all your displays or just one. The heatmaps are saved in `heatmap.json` and never uploaded; **Settings → Danger zone** clears either one.
- **Sign in with cubityfir.st** from Settings. The upload token is kept in Windows Credential Manager, never in a file. You can also paste a token made under **Devices** on the site.
- **Installs itself** for the current user on first launch, with no admin rights needed: a Start menu shortcut, an optional Desktop shortcut, an entry in **Settings › Apps**, and optional **Start with Windows**. Choose **Keep portable** to skip it.
- **Updates itself** once installed: it checks GitHub releases half a minute after starting and every 6 hours, downloads a newer version in the background, and installs it when you choose **Restart to update** in Settings › General, or when you **Quit** from the tray. Releases are signed, and keypulse checks the signature before installing. Portable copies don't update.
- **Export, back up and restore** under **Settings → Data**: your counts per day, and keys per app per day, as CSV files, and everything worth keeping as one backup file. See [Backups](#backups).
- **Reliable uploads.** Batches are idempotent and retried with backoff (30 s, doubling up to 30 min), or as soon as the internet is back. Rejected batches (400/413) are set aside; an invalid token (401/403) pauses uploads until you sign in again.
- **Advanced tracking** (opt-in, local only): your most-typed words, a word map of what usually comes next, and common phrases and sentences.
- **Shortcuts** (opt-in, local only): the key combinations you press most in any app, such as Ctrl+C, Alt+Tab and Win+Shift+S, ranked with their counts over any range of days. Keys are named the way **Settings › Keyboard** labels them.
- **App tracking** (opt-in): keypresses per program (`code.exe`, …), on the **Apps** page over any range of days, and shown only to you on the site. The **Keys** page can also shade the keyboard for one app; which keys you press in each app stays on this computer. Password managers are never counted per app.
- **Excluded apps**: pick programs in **Settings › Excluded apps**, or type a name such as `game.exe`, to leave them out of App tracking, Advanced tracking and Shortcuts straight away, including counts still waiting to upload. The major password managers always are. Excluding an app offers to delete the history already kept for it on this computer, which can't be undone; counts already on the site stay there. Keys and clicks in excluded apps still count towards your totals, trends and heatmaps, just not under the app's name.

Closing the window keeps keypulse running in the tray; choose **Quit** from the tray menu to stop it.

### Advanced tracking and privacy

While it's on, keystrokes are turned back into text in memory, and only lower-case word, phrase and sentence counts are saved, in `words.json`. The text itself is never saved and nothing is uploaded. Backspaced typos aren't counted. It skips keypulse itself, the major password managers, the apps you exclude in Settings, classic Windows password boxes, IME input, any token with digits or symbols, single letters other than "a" and "I", and keys in an app where a letter key was just held down (games, where you hold W to walk). Password fields in browsers and most modern apps **can't** be detected, though, so a letters-only password typed there would be counted as a word. To keep a word off the Words page, such as one from a password, press **Hide a word…** there: it's removed from the counts along with the sentences it was in, and sentences with it aren't counted from then on. The hidden words themselves are kept in Windows Credential Manager, not in a file, and are never shown. **Clear word data** in Settings erases everything counted, and keeps words hidden.

### Shortcuts and privacy

While **Count keyboard shortcuts** is on (Settings › General, or the Shortcuts page), keypulse counts a key pressed while Ctrl, Alt or Win is held, per day, on your computer. It saves the combination and how often it was pressed, not when, in what order, or in which app, and nothing is uploaded. Combinations that type something are ordinary typing, so they're never counted: Shift plus a key, AltGr, Ctrl+Alt where your keyboard layout types a character with it, and Alt codes on the numpad. Shortcuts pressed in the major password managers, or in apps you exclude in Settings, are left out too. So are shortcuts with keys the on-screen keyboard doesn't have, such as media keys, and ones sent by other programs. keypulse asks Windows which modifiers are held at each press, so one whose release it missed (after Win+L, say) doesn't turn typing into shortcuts. **Settings › Danger zone** clears what was counted.

### Backups

**Settings → Data** saves three kinds of file, each where you choose:

- **Counts per day** (CSV): `date,keys,clicks,scroll,travel_px,travel_m`, a row per day with counts. Metres assume 110 pixels per inch, like the app.
- **Keys per app** (CSV, when some were kept): `date,app,keys`, a row per app per day. It says how many keys, not which.
- **A backup** (`.keypulse-backup`): lifetime totals, counts per day and per app, shortcuts, both heatmaps, settings and batches that haven't uploaded yet.

A backup is not encrypted. The words, phrases and sentences from Advanced tracking are only in it if you tick **Include words, phrases and sentences**, and then anyone who opens the file can read them. The upload token and the hidden words are never in it.

**Restore** checks the file (a damaged one, or one from a newer keypulse, is refused), shows what's in it and asks before replacing anything. It replaces rather than merges, so what was counted since the backup goes from this computer, though not from the site. The files change all together or not at all, even if keypulse is stopped partway.

- What it replaces is kept first in `before-restore.keypulse-backup`; **Undo last restore** brings it back. Only the latest is kept. Clearing something in the Danger zone, hiding a word or forgetting an app takes it out of that copy too, but not out of backups you've saved.
- Uploads aren't repeated. Backing up and restoring first seal what's pending into a batch, and the server ignores a batch it already has.
- The computer keeps its own id, device name, server, sign-in, tracking switches and excluded apps, so a backup can be restored on a second computer. Batches the first one never uploaded are sent as the first one's.
- Words hidden on this computer are left out of the words restored. A backup can't bring the hidden list with it, so on another computer, or after deleting keypulse's data, hide them again: until then they count, and an older backup can bring them back. keypulse says so when a backup was made with more words hidden than there are here.

## Build

```sh
cargo run            # debug build, with Rune's headless tooling
cargo run --release  # no console window
rune dev             # hot-patches src/view.rs (needs rune-cli)
cargo test
cargo run -- --snap lit.png --scene lit --settle   # headless render; scenes: lit, keys-app, keys-layout, keys-wide, keys-compact, keys-app-menu, keys-app-search, keys-heat-menu, keys-magma, custom-range, trends, trends-week, trends-year, trends-custom, trends-empty, privacy, settings, settings-advanced, settings-privacy, settings-general, settings-keyboard, settings-exclude, settings-exclude-search, settings-exclude-ask, settings-exclude-empty, settings-data, settings-restore, settings-danger, error, words, words-hide, words-off, shortcuts, shortcuts-few, shortcuts-empty, shortcuts-off, apps, apps-off, clicks, hover, clicks-save-menu, setup, setup-options; --theme light
```

To run a debug build beside the keypulse you use, set `KEYPULSE_APP_ID` to an id of its own (`app.keypulse.test`) and `KEYPULSE_DATA_DIR` to an empty folder.

Rust **1.99.1** is pinned in `rust-toolchain.toml` because Rune needs it; older cargo reports `no matching package named rune`. Uninstall with **Settings › Apps** or `keypulse.exe --uninstall` (add `--quiet` to keep your data without asking).

## Releasing

Bump `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, and commit both. Then publish a release tagged `v` plus that version (`v0.2.0`). The Release workflow refuses a tag that doesn't match, builds, and attaches the exe, a zip of it and `latest.json`, which installed copies read to update. It signs `latest.json` with the `KEYPULSE_UPDATE_SIGNING_KEY` repository secret, made with Rune's `rune-update-sign keygen`; the public half is `PUBLIC_KEY` in `src/update.rs`. Pre-releases get no `latest.json`, and a release that has one is never re-signed: to fix a release, publish a new version. Don't promote a pre-release to a full release either: that doesn't run the workflow, so the latest release would have no `latest.json`; publish a new version instead. The workflow marks the release as latest once it's signed, unless a newer version already is; if only that job (`latest`) fails, use **Re-run failed jobs**. Until the workflow finishes, installed copies that check find no `latest.json` and show an error until their next check, 6 hours later.

## Data

Everything lives in `%APPDATA%\keypulse` (override with `KEYPULSE_DATA_DIR`): `config.json` (settings, including the apps you exclude), `state.json` (totals, today's counts and the upload queue), `words.json` (Advanced tracking), `heatmap.json` (click and hover heatmaps), `days.json` (counts per local day, for the keyboard heatmap, Trends, Shortcuts and Apps; never uploaded; today's join it when the day ends or keypulse quits), `before-restore.keypulse-backup` (what the last restore replaced, words included if they were replaced), the cached account in `account.json` / `avatar.bin`, and the updater's state in `update.json`. For development, `KEYPULSE_ENDPOINT`, `KEYPULSE_TOKEN` and `KEYPULSE_PUSH_EVERY_KEYS` override the saved settings.

The ingest API, sign-in flow (loopback redirect + PKCE) and site are documented in [`worker/README.md`](worker/README.md).

## Layout

| Path | What it does |
| --- | --- |
| `src/input/` | Low-level keyboard and mouse hooks, and (`text_windows.rs`) reading keys back as text for Advanced tracking. |
| `src/heatmap.rs` | Click and hover heatmaps: binning per display, rendering, and full-size images to save. |
| `src/backup.rs` | CSV exports, and what a backup holds and how it's checked. |
| `src/history.rs` | Counts per local day and the keyboard heatmap's date ranges. |
| `src/sums.rs` | What the past days came to, so a redraw only adds today's counts. |
| `src/trends.rs` | The Trends page's totals, bars and streaks, from the counts per day. |
| `src/palette.rs` | The keyboard heatmap's colour ramps and scales, matching the website's. |
| `src/keyboard.rs` | The 104-key layout and scan-code mapping. |
| `src/shortcuts.rs` | Which key combinations count as shortcuts, and their names. |
| `src/stats.rs` | Lock-free counters, batches and key glows. |
| `src/sync.rs` | Sealing batches, uploads, retries and saving state. |
| `src/online.rs` | Whether Windows says there's internet. |
| `src/exclude.rs` | The apps left out of App tracking, Advanced tracking and Shortcuts. |
| `src/words.rs` | Advanced tracking's word, phrase and sentence counts. |
| `src/account.rs` | `GET /v1/me` and the profile picture. |
| `src/connect.rs` | Sign in with cubityfir.st. |
| `src/install.rs` | Installing, Start with Windows and uninstalling. |
| `src/update.rs` | Updating the installed copy from GitHub releases. |
| `src/store.rs` | Config, state and the credential store. |
| `src/view.rs` | The UI. |
| `worker/` | The Cloudflare Worker (site and ingest). |
