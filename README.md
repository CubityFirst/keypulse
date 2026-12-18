# keypulse

A small monochrome desktop app, built with [Rune](https://github.com/anomalyco/rune), that counts your keypresses, mouse clicks, scroll and pointer travel. While its window is open, each key on the on-screen keyboard lights up as you press it and fades out gently when you let go. Every **50,000 keypresses** or **6 hours**, whichever comes first (both can be changed), it uploads the counts to the keypulse Worker.

By default it records counts only: how many times each key was pressed, by physical position. It doesn't record which characters you typed, in what order, or when. The opt-in **Advanced tracking** setting (below) is the one exception, and its data never leaves your computer.

## Words (Advanced tracking)

Turn on **Advanced tracking** in Settings, or from the **Words** tab, to see:

- **Top words:** the ten words you type most. Click one to point the word map at it.
- **Word map:** the words you type most often right after the selected word, and the most likely run of words starting from it.
- **Common phrases:** runs of three to six words you repeat across different sentences.
- **Common sentences:** whole sentences of two to fourteen words that you've typed more than once.
- **Totals:** words typed, distinct words, typing speed (counting only time spent typing), and the share of keystrokes that weren't corrections.

How it works:

- While it's on, each key press goes to a background thread with the keyboard layout and the focused window. That thread turns it back into text with `ToUnicodeEx`, without disturbing dead keys in the app you're typing into.
- It keeps the sentence you're typing in memory and edits it as you press Backspace or Ctrl+Backspace, so a typo you fix isn't counted.
- The sentence is counted when it ends: on Enter, after `.` `!` or `?` and a space, on a click, arrow key or shortcut, when you switch fields or windows, or after a ten-second pause.
- Only lower-case counts are kept, in `words.json`; the text itself is never saved and nothing is uploaded. Each table keeps its most frequent entries and drops the rarest once it grows past its cap (30,000 words; 80,000 pairs and phrases; 20,000 sentences).
- **Clear word data** in Settings erases everything; press it twice.

What it skips:

- Keys typed into keypulse itself.
- Keys typed into password managers: 1Password, Bitwarden, Dashlane, Enpass, KeePass, KeePassXC, Keeper, LastPass, NordPass, Proton Pass and RoboForm.
- Keys typed into classic Windows password boxes. Password fields in browsers and most modern apps can't be detected this way, so treat Advanced tracking as able to see what you type there.
- Any token containing digits or symbols (most passwords, email addresses, URLs, code). These are never counted as words and break up phrases. A password made only of letters would still be counted as a word, so turn tracking off or clear the data if that matters to you.
- Text entered through an IME composition window (Chinese, Japanese, Korean input). Accents typed with dead keys are dropped, but the letter is still counted.

**Track which apps you type in** is an optional setting, off by default. When it's on, each counted keypress is also credited to the program in the foreground, by its executable name, such as `code.exe`. Store apps are credited to the app itself rather than `ApplicationFrameHost`. Uploads then carry `"apps": { "code.exe": 31000, … }`. Only you see this, on your overview on the site; public profiles never show it. Turning the setting off takes effect straight away and also strips app names from batches that haven't uploaded yet. To erase what's already uploaded, use **Delete app history** on the site's Account page.

## Run

```sh
cargo run            # debug build, with Rune's headless tooling
cargo run --release  # no console window
rune dev             # hot-patches src/view.rs (needs rune-cli)
cargo test
```

The project pins Rust **1.99.1** in `rust-toolchain.toml`, because Rune needs it. Older cargo versions can't parse Rune's manifests and report `no matching package named rune`.

Closing the window keeps keypulse counting in the system tray. To stop it, choose **Quit** from the tray menu. Only one copy runs at a time.

## Install

There's no separate installer. The first time a release build runs from anywhere else, such as Downloads, it offers to install itself for the current user. No admin rights are needed:

- It copies itself to `%LOCALAPPDATA%\Programs\keypulse` and starts from there.
- It adds a Start menu shortcut, unless you untick it.
- It adds an entry under **Settings › Apps**, so you can uninstall it like any other app.
- If you tick **Start with Windows**, it starts in the tray when you sign in.

To skip installing, choose **Keep portable**. It won't ask again, and you can install later from Settings. Settings also has **Start with Windows**. If you turn keypulse off under Task Manager › Startup apps, it stays off until you turn it back on there. Debug builds never offer to install on their own.

Uninstalling (from Settings › Apps, or `keypulse.exe --uninstall`) asks a running copy to save and quit, and removes the startup entry. It then asks whether to delete your data as well:

- **No** (the default) keeps `%APPDATA%\keypulse` and the upload token, ready for a reinstall.
- **Yes** deletes them too.

`--uninstall --quiet` never asks and keeps the data. Rune's `win_install` handles the Start menu shortcut, the Apps entry and removal; see `src/install.rs`.

## Connect it

1. In keypulse, open **Settings** and click **Sign in with cubityfir.st**.
2. Your browser opens keypulse.cubityfir.st. Sign in, then click **Allow** to connect this computer. The app receives a new upload token (`kp_…`) and saves it in Windows Credential Manager; it is never written to a file. Signing in again from the same computer replaces its earlier token.

   Under the hood this is a loopback redirect with PKCE (RFC 8252): the app listens on `127.0.0.1` on a random port, and the site sends back a one-time code, which the app trades for the token at `POST /app/token`. The token never appears in a URL. The Worker side is described in `worker/README.md`.

The top left of the window shows who keypulse uploads as: your profile picture, name and email, from `GET /v1/me`. It's checked at startup, after the token changes, and hourly. The answer and the picture are cached in `account.json` and `avatar.bin` so they show straight away, even offline. Click it to open Settings, where **Sign out** revokes the token on the server (`POST /v1/token/revoke`, best effort), removes it from Credential Manager and forgets the cached account. Batches still queued upload after the next sign-in.

To set the token by hand instead, create one under **Devices** on keypulse.cubityfir.st, paste it into **Upload token** in Settings, and click **Save**.
3. The ingest URL defaults to `https://keypulse.cubityfir.st/v1/ingest`.

Each upload is one batch: `POST /v1/ingest` with `Authorization: Bearer <token>` and a JSON body:

```json
{
  "id": "uuid", "device_id": "uuid", "device_name": "PC", "app_version": "0.1.0",
  "started_at": 1765000000000, "ended_at": 1765021600000, "reason": "threshold",
  "keys_total": 50000,
  "keys": { "KeyA": 3120, "Space": 7004, "Other": 12 },
  "mouse": { "left": 0, "right": 0, "middle": 0, "back": 0, "forward": 0, "wheel": 0, "hwheel": 0, "distance_px": 0 }
}
```

- **`reason`** is `threshold`, `interval` or `manual`.
- **`apps`** is present only while app tracking is on. It holds keypresses per program, and its total can be lower than `keys_total`.
- **`keys`** uses `KeyboardEvent.code` names for positions on a full-size ANSI keyboard, so the counts can drive a heatmap whatever the keyboard layout.
- **Retries:** a batch gets its `id` when it is sealed, so retrying it is idempotent.
- **How responses are handled:**
  - **2xx:** the upload succeeded. A duplicate counts as success.
  - **400 / 413:** the batch is set aside under `rejected` in `state.json` and not retried.
  - **401 / 403:** the batch stays queued, the window shows *upload token invalid*, and uploads pause until you sign in again or the settings change.
  - **Anything else:** the upload is retried with backoff, starting at 30 s and doubling up to 30 min.

## Files

Data lives in `%APPDATA%\keypulse`; set `KEYPULSE_DATA_DIR` to put it somewhere else.

- `config.json`: the ingest URL, device id and name, push thresholds, and the Advanced tracking and `track_apps` switches.
- `state.json`: lifetime totals, the counts (and per-app counts) not yet sealed into a batch, and the upload queue. It is saved every 30 s, after each upload, and on quit.
- `words.json`: Advanced tracking's word, pair, phrase and sentence counts. It is saved every 30 s while you type and on quit, and is never uploaded.

For development, these environment variables override the saved settings: `KEYPULSE_ENDPOINT`, `KEYPULSE_TOKEN` and `KEYPULSE_PUSH_EVERY_KEYS`.

## Layout

| Path | What it does |
| --- | --- |
| `src/input/` | Windows low-level keyboard and mouse hooks on their own thread. Ignores injected input and key auto-repeat. Accumulates touchpad wheel fractions. |
| `src/keyboard.rs` | The 104-key layout, mapping scan codes to key codes. |
| `src/stats.rs` | Lock-free counters, tallies, batches, and the `Live<f32>` glows. |
| `src/sync.rs` | Sealing batches, uploads and retries, saving state, and the UI snapshot. |
| `src/words.rs` | Advanced tracking: rebuilding sentences from keystrokes, counting words, pairs, phrases and sentences, and the Words page's data. Runs on its own thread. |
| `src/input/text_windows.rs` | What the hook captures for Advanced tracking, reading it back as text with `ToUnicodeEx`, and spotting password boxes and password managers. |
| `src/account.rs` | Who the token belongs to (`GET /v1/me`), and downloading and decoding the profile picture. |
| `src/connect.rs` | "Sign in with cubityfir.st": the loopback listener, PKCE, and the code-for-token exchange. |
| `src/store.rs` | Config and state files, and the token in the credential store. |
| `src/install.rs` | Installing for the current user, Start with Windows, and uninstalling. |
| `src/view.rs` | The UI. Glows are `Live` values set straight from the input thread, so a keypress repaints one key without rebuilding the view. |
| `worker/` | The Cloudflare Worker (site and ingest), configured with `cf` and `cloudflare.config.ts`. |

Headless renders:

```sh
cargo run -- --snap lit.png --scene lit --settle   # also: --scene settings, --scene error, --scene words, --scene words-off, --theme light
```

Global input capture is Windows-only for now. On other platforms the app runs and shows a message in place of counts.
