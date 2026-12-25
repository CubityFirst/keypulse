//! Settings and saved counts on disk, and the ingest token in the OS credential store.
//!
//! Files live in `%APPDATA%\keypulse`; `KEYPULSE_DATA_DIR` overrides the location. Headless runs (`--snap`, tests) get
//! a store with no directory and never touch disk.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::backup::{self, Contents};
use crate::exclude::ExcludedApps;
use crate::heatmap::HeatSaved;
use crate::history::DaysSaved;
use crate::keyboard::Layout;
use crate::palette::{Palette, Scale};
use crate::stats::{Batch, Tally};
use crate::words::{Hidden, WordStats};

pub const DEFAULT_PUSH_EVERY_KEYS: u64 = 50_000;
pub const DEFAULT_PUSH_EVERY_HOURS: f64 = 6.0;
pub const DEFAULT_ENDPOINT: &str = "https://keypulse.cubityfir.st/v1/ingest";

/// Credential-store service name for the upload token (Windows Credential Manager on Windows).
const TOKEN_SERVICE: &str = "app.keypulse.upload-token";

/// Credential-store service name for the words hidden from Advanced Tracking.
const HIDDEN_SERVICE: &str = "app.keypulse.hidden-words";

/// A backup of what the last restore replaced. Each restore replaces it along with the rest.
pub const BEFORE_RESTORE: &str = "before-restore.keypulse-backup";

/// Held while [`BEFORE_RESTORE`] is replaced or edited: the sync and words threads both do.
static BEFORE_RESTORE_LOCK: Mutex<()> = Mutex::new(());

/// While this file exists, the files staged by [`Store::replace_all`] are complete and must
/// replace the ones they're named after.
const RESTORE_READY: &str = "restore.ready";

/// The files holding settings and counts, which a restore replaces.
const RESTORED: [&str; 5] = ["config.json", "state.json", "days.json", "heatmap.json", "words.json"];

/// How often, and how far apart, to try a file another program has open.
const READ_TRIES: u32 = 10;
const READ_AGAIN: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Full ingest URL; batches are POSTed here.
    pub endpoint: String,
    /// Random id generated on first run; distinguishes this machine's batches.
    pub device_id: String,
    pub device_name: String,
    pub push_every_keys: u64,
    pub push_every_hours: f64,
    /// Advanced Tracking: count the words, phrases and sentences typed, on this computer only.
    pub advanced_tracking: bool,
    /// Upload how many keys were pressed in each app (by executable name). Off by default.
    pub track_apps: bool,
    /// Apps left out of app tracking and Advanced Tracking, besides password managers.
    #[serde(deserialize_with = "crate::keyboard::or_default")]
    pub excluded_apps: ExcludedApps,
    /// Count shortcuts such as Ctrl+C, on this computer only. Off by default.
    pub track_shortcuts: bool,
    /// Privacy Mode: blur the name and email (footer and Account tab) until the pointer is over them.
    pub privacy_mode: bool,
    /// How the on-screen keyboard is drawn (size, shape, split and labels). Kept on this computer.
    #[serde(deserialize_with = "crate::keyboard::or_default")]
    pub keyboard: Layout,
    /// The keyboard heatmap's colours. Display only.
    pub heat_palette: Palette,
    /// The keyboard heatmap's curve from count to shade. Display only.
    pub heat_scale: Scale,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            endpoint: DEFAULT_ENDPOINT.into(),
            device_id: String::new(),
            device_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "this computer".into()),
            push_every_keys: DEFAULT_PUSH_EVERY_KEYS,
            push_every_hours: DEFAULT_PUSH_EVERY_HOURS,
            advanced_tracking: false,
            track_apps: false,
            excluded_apps: ExcludedApps::default(),
            track_shortcuts: false,
            privacy_mode: false,
            keyboard: Layout::default(),
            heat_palette: Palette::Grayscale,
            heat_scale: Scale::Sqrt,
        }
    }
}

impl Config {
    pub fn interval_ms(&self) -> i64 {
        (self.push_every_hours.max(0.05) * 3_600_000.0) as i64
    }

    /// The ingest URL, or `None` when it isn't usable.
    /// Plain `http` is accepted only for local development servers.
    pub fn endpoint_url(&self) -> Option<&str> {
        let url = self.endpoint.trim();
        // The host has to end there, or be followed by a port: `localhost.example.com` isn't local.
        let ends = |rest: &str| rest.is_empty() || rest.starts_with(['/', '?', '#']);
        let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"].iter().filter_map(|p| url.strip_prefix(p)).any(|rest| {
            ends(rest) || rest.strip_prefix(':').is_some_and(|port| ends(port.trim_start_matches(|c: char| c.is_ascii_digit())))
        });
        (url.starts_with("https://") && url.len() > 8 || local).then_some(url)
    }

    /// These settings after restoring a backup made with `from`. Anything not named here stays as
    /// it is on this computer: its id, as two computers sharing one would sign each other out; the
    /// server, as the upload token is sent there; and what's tracked and which apps are excluded, as that's
    /// chosen here.
    pub fn restoring(&self, from: &Config) -> Config {
        Config {
            push_every_keys: from.push_every_keys,
            push_every_hours: from.push_every_hours,
            privacy_mode: self.privacy_mode || from.privacy_mode, // never uncovers a name
            keyboard: from.keyboard,
            heat_palette: from.heat_palette,
            heat_scale: from.heat_scale,
            ..self.clone()
        }
    }
}

/// Who the upload token belongs to, as `GET /v1/me` last said. Cached in `account.json` so the
/// window shows it straight away, even offline; the picture's bytes live in `avatar.bin`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub name: Option<String>,
    pub email: Option<String>,
    /// Profile picture URL (`https://` only).
    pub picture: Option<String>,
    /// The picture URL that `avatar.bin` was downloaded from, if it's cached.
    pub avatar_source: Option<String>,
    /// [`crate::account::fingerprint`] of the token this account was looked up with.
    pub token_fingerprint: Option<String>,
}

impl Account {
    /// The name to show: the display name, else the email.
    pub fn display_name(&self) -> Option<&str> {
        [self.name.as_deref(), self.email.as_deref()].into_iter().flatten().map(str::trim).find(|s| !s.is_empty())
    }
}

/// Everything counted, kept across restarts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Totals of every sealed batch, uploaded or still queued.
    pub lifetime: Tally,
    /// Counts not yet sealed into a batch.
    pub pending: Tally,
    /// Keypresses per app not yet sealed into a batch (only while app tracking is on).
    pub pending_apps: BTreeMap<String, u64>,
    /// When the current pending batch started (Unix ms).
    pub batch_started_at: i64,
    pub last_push_at: Option<i64>,
    /// Sealed batches waiting to upload, oldest first.
    pub outbox: Vec<Batch>,
    /// Batches the Worker refused as malformed or too large (HTTP 400/413). Kept for inspection,
    /// never retried.
    pub rejected: Vec<Batch>,
    /// The days that changed since `days.json` was last written, normally just today, as of the
    /// last save ([`crate::history::DayLog::unfiled`]). Here so that they always match `pending`.
    /// They replace the same days in `days.json`. Versions up to 0.1.8 leave this out.
    #[serde(skip_serializing_if = "DaysSaved::is_empty")]
    pub recent_days: DaysSaved,
}

/// `rune::WindowPlacement` as saved in `window.json`: the frame in physical desktop pixels.
#[derive(Serialize, Deserialize)]
struct WindowSpot {
    position: (i32, i32),
    content_size: (u32, u32),
    scale: f64,
    maximized: bool,
    /// While maximized, the frame restoring it returns to.
    restore: Option<((i32, i32), (u32, u32))>,
}

impl From<&rune::WindowPlacement> for WindowSpot {
    fn from(p: &rune::WindowPlacement) -> Self {
        Self { position: p.position, content_size: p.content_size, scale: p.scale, maximized: p.maximized, restore: p.restore }
    }
}

impl From<WindowSpot> for rune::WindowPlacement {
    fn from(s: WindowSpot) -> Self {
        Self { position: s.position, content_size: s.content_size, scale: s.scale, maximized: s.maximized, restore: s.restore, ..Self::default() }
    }
}

/// Settings the environment overrides (`KEYPULSE_ENDPOINT` and `KEYPULSE_PUSH_EVERY_KEYS`, handy
/// for dev). They apply while keypulse runs and are never saved.
#[derive(Clone, Debug, Default)]
struct Overrides {
    endpoint: Option<String>,
    push_every_keys: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: Option<PathBuf>,
    overrides: Overrides,
}

impl Store {
    pub fn open(headless: bool) -> Self {
        let overrides = Overrides {
            endpoint: std::env::var("KEYPULSE_ENDPOINT").ok(),
            push_every_keys: std::env::var("KEYPULSE_PUSH_EVERY_KEYS").ok().and_then(|v| v.parse().ok()),
        };
        if headless {
            return Self { dir: None, overrides };
        }
        let dir = std::env::var_os("KEYPULSE_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("APPDATA").map(|dir| Path::new(&dir).join("keypulse")));
        Self { dir, overrides }
    }

    /// The data folder; `None` in headless runs.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    #[cfg(test)]
    pub fn at(dir: PathBuf) -> Self {
        Self { dir: Some(dir), overrides: Overrides::default() }
    }

    /// Checks that whatever settings and counts there are can be read, waiting a moment for a
    /// program that has one open. Call at startup before loading anything: a file that can't be
    /// read would look like a first run, and be replaced by an empty one at the next save.
    pub fn check_readable(&self) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        for name in RESTORED {
            read_file(&dir.join(name)).map_err(|err| format!("{}: {err}", dir.join(name).display()))?;
        }
        Ok(())
    }

    /// Loads settings, creating and saving a device id on first run, with the environment's
    /// [`Overrides`] applied.
    pub fn load_config(&self) -> Config {
        let mut config: Config = self.read("config.json").unwrap_or_default();
        if config.device_name.trim().is_empty() {
            config.device_name = Config::default().device_name; // The server refuses a blank one.
        }
        if config.device_id.is_empty() {
            config.device_id = uuid::Uuid::new_v4().to_string();
            let _ = self.write("config.json", &config);
        }
        if let Some(endpoint) = &self.overrides.endpoint {
            config.endpoint = endpoint.clone();
        }
        if let Some(n) = self.overrides.push_every_keys {
            config.push_every_keys = n;
        }
        config
    }

    pub fn save_config(&self, config: &Config) -> std::io::Result<()> {
        self.write("config.json", &self.without_overrides(config))
    }

    /// `config` as it belongs in the file: a setting that still has the environment's value goes
    /// back to the one in the file.
    pub fn without_overrides(&self, config: &Config) -> Config {
        let mut config = config.clone();
        let endpoint = self.overrides.endpoint.as_ref() == Some(&config.endpoint);
        let push_every_keys = self.overrides.push_every_keys == Some(config.push_every_keys);
        if endpoint || push_every_keys {
            let file: Config = self.read("config.json").unwrap_or_default();
            if endpoint {
                config.endpoint = file.endpoint;
            }
            if push_every_keys {
                config.push_every_keys = file.push_every_keys;
            }
        }
        config
    }

    pub fn load_saved(&self) -> Saved {
        self.read("state.json").unwrap_or_default()
    }

    /// Whether it worked, like the other saves of counts here.
    pub fn save_saved(&self, saved: &Saved) -> bool {
        self.write_with("state.json", saved, false).is_ok()
    }

    /// The click and hover heatmaps. Kept apart from `state.json`, which they would dwarf,
    /// and never uploaded.
    pub fn load_heat(&self) -> HeatSaved {
        self.read("heatmap.json").unwrap_or_default()
    }

    /// Written compact: a number per line made it nearly four times the size.
    pub fn save_heat(&self, heat: &HeatSaved) -> bool {
        self.write_with("heatmap.json", heat, false).is_ok()
    }

    /// Counts per day, for the keyboard heatmap's date ranges, but for the days still in
    /// [`Saved::recent_days`]. Never uploaded. Written compact: it grows by a day at a time.
    pub fn load_days(&self) -> DaysSaved {
        self.read_with("days.json", DaysSaved::read).unwrap_or_default()
    }

    pub fn save_days(&self, days: &DaysSaved) -> bool {
        self.write_with("days.json", days, false).is_ok()
    }

    /// Where the window was when Restart to update was pressed, so the new version opens there.
    /// Read once: the file goes as soon as it's taken, so later launches open where they would.
    pub fn take_window(&self) -> Option<rune::WindowPlacement> {
        let spot: WindowSpot = self.read("window.json")?;
        self.clear_window();
        Some(spot.into())
    }

    pub fn save_window(&self, placement: &rune::WindowPlacement) {
        let _ = self.write("window.json", &WindowSpot::from(placement));
    }

    pub fn clear_window(&self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join("window.json"));
        }
    }

    pub fn load_account(&self) -> Option<Account> {
        self.read("account.json")
    }

    /// Saves the account, or forgets it (and its picture) when `None`.
    pub fn save_account(&self, account: Option<&Account>) {
        match account {
            Some(account) => _ = self.write("account.json", account),
            None => {
                if let Some(dir) = &self.dir {
                    // Leftovers of interrupted writes or unreadable files carry the account too.
                    for name in ["account.json", "account.json.tmp", "account.json.bad", "avatar.bin", "avatar.bin.tmp"] {
                        let _ = std::fs::remove_file(dir.join(name));
                    }
                }
            }
        }
    }

    /// The cached profile picture, still encoded (PNG, JPEG, …).
    pub fn load_avatar(&self) -> Option<Vec<u8>> {
        std::fs::read(self.dir.as_ref()?.join("avatar.bin")).ok()
    }

    /// Saves (or with `None` removes) the cached picture; `true` if that worked.
    pub fn save_avatar(&self, bytes: Option<&[u8]>) -> bool {
        let Some(dir) = &self.dir else { return true };
        let path = dir.join("avatar.bin");
        let result = match bytes {
            Some(bytes) => std::fs::create_dir_all(dir).and_then(|()| {
                let tmp = dir.join("avatar.bin.tmp");
                std::fs::write(&tmp, bytes)?;
                std::fs::rename(&tmp, &path)
            }),
            None => std::fs::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        if let Err(err) = &result {
            eprintln!("keypulse: couldn't save avatar.bin: {err}");
        }
        result.is_ok()
    }

    /// The upload token: `KEYPULSE_TOKEN` if set, else the OS credential store.
    /// Blocks (the store may prompt), so call it off the UI thread.
    pub fn read_token(&self) -> Option<String> {
        if let Some(token) = std::env::var("KEYPULSE_TOKEN").ok().filter(|t| !t.is_empty()) {
            return Some(token);
        }
        self.dir.as_ref()?;
        let credential = rune::credentials::Credentials::system().read(TOKEN_SERVICE).ok()??;
        String::from_utf8(credential.secret().to_vec()).ok().filter(|t| !t.is_empty())
    }

    /// Forgets the upload token (sign out). A token from `KEYPULSE_TOKEN` stays set.
    pub fn delete_token(&self) -> Result<(), String> {
        if self.dir.is_none() {
            return Ok(());
        }
        rune::credentials::Credentials::system()
            .delete(TOKEN_SERVICE)
            .map(|_| ())
            .map_err(|e| format!("Couldn't remove the token: {e}"))
    }

    pub fn write_token(&self, token: &str) -> Result<(), String> {
        if self.dir.is_none() {
            return Ok(());
        }
        rune::credentials::Credentials::system()
            .write(TOKEN_SERVICE, "ingest", token.as_bytes())
            .map_err(|e| format!("Couldn't save the token: {e}"))
    }

    /// Advanced Tracking's counts. Kept apart from `state.json` and never uploaded.
    pub fn load_words(&self) -> Option<WordStats> {
        self.read("words.json")
    }

    pub fn save_words(&self, words: &WordStats) -> bool {
        self.write_with("words.json", words, false).is_ok()
    }

    /// Deletes an unreadable `words.json` that was kept ([`Store::read`]): it can't be edited, so
    /// words that were cleared or hidden would still be in it.
    pub fn remove_unreadable_words(&self) {
        if let Some(dir) = &self.dir {
            for name in ["words.json.bad", "words.json.tmp"] {
                let _ = std::fs::remove_file(dir.join(name));
            }
        }
    }

    /// Deletes an unreadable `days.json` that was kept ([`Store::read_with`]): it can't be edited, so
    /// the history that was cleared would still be in it.
    pub fn remove_unreadable_days(&self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join("days.json.bad"));
        }
    }

    /// The words never to show or count. In the OS credential store, not a file: one of them may
    /// be from a password. An error means there may be some that couldn't be read. Blocks.
    pub fn load_hidden(&self) -> Result<Hidden, String> {
        use rune::credentials::{CredentialError, Credentials};
        if self.dir.is_none() {
            return Ok(Hidden::default());
        }
        match Credentials::system().read(HIDDEN_SERVICE) {
            Ok(Some(found)) => serde_json::from_slice(found.secret()).map_err(|_| "The hidden words are unreadable.".into()),
            Ok(None) | Err(CredentialError::Unsupported) => Ok(Hidden::default()),
            Err(e) => Err(format!("Couldn't read the hidden words: {e}")),
        }
    }

    /// Replaces the hidden words. Blocks.
    pub fn save_hidden(&self, hidden: &Hidden) -> Result<(), String> {
        use rune::credentials::{CredentialError, Credentials};
        if self.dir.is_none() {
            return Ok(());
        }
        let store = Credentials::system();
        let result = if hidden.is_empty() {
            store.delete(HIDDEN_SERVICE).map(|_| ())
        } else {
            serde_json::to_vec(hidden).map_err(|_| CredentialError::Invalid).and_then(|json| store.write(HIDDEN_SERVICE, "words", &json))
        };
        result.map_err(|e| match e {
            CredentialError::Invalid => "There are too many hidden words to save.".into(),
            e => format!("Couldn't save the hidden words: {e}"),
        })
    }

    /// Replaces the files of a restore (each a name in [`RESTORED`], or [`BEFORE_RESTORE`], and its
    /// new contents) all together: on an error none of them changed, and if keypulse stops partway,
    /// [`Store::finish_restore`] does the rest when it next starts. Nothing else may write them
    /// meanwhile. `false` if one is in use, so it waits for that or for its next save. Clearing
    /// counts that are in more than one file works the same way.
    pub fn replace_all(&self, files: &[(&str, Vec<u8>)]) -> Result<bool, String> {
        let Some(dir) = &self.dir else { return Ok(true) };
        let _lock = BEFORE_RESTORE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // Anything staged before, finished or not, must not mix with these.
        self.finish_restore();
        let staged = || -> std::io::Result<()> {
            if dir.join(RESTORE_READY).try_exists()? {
                return Err(std::io::Error::other("an earlier restore hasn't finished"));
            }
            std::fs::create_dir_all(dir)?;
            for (name, bytes) in files {
                debug_assert!(RESTORED.contains(name) || *name == BEFORE_RESTORE, "{name}");
                write_whole(&dir.join(format!("{name}.restore")), bytes)?;
                // Left by a save that was cut off, it may hold what's being cleared.
                let _ = std::fs::remove_file(dir.join(format!("{name}.tmp")));
            }
            write_whole(&dir.join(RESTORE_READY), b"")
        }();
        if let Err(err) = staged {
            self.finish_restore(); // Not ready, so this only clears up.
            return Err(format!("Couldn't write to the data folder: {err}."));
        }
        Ok(self.finish_restore())
    }

    /// Puts the files of a restore in place if they were all written, and otherwise clears up what
    /// was. Call at startup before loading anything. A file that can't be replaced now is tried
    /// again at the next start, unless it's saved before then; `false` if there is one.
    pub fn finish_restore(&self) -> bool {
        let Some(dir) = &self.dir else { return true };
        let ready = dir.join(RESTORE_READY);
        let is_ready = ready.exists();
        let mut done = true;
        for name in RESTORED.into_iter().chain([BEFORE_RESTORE]) {
            let staged = dir.join(format!("{name}.restore"));
            if !staged.exists() {
                continue;
            }
            let result = if is_ready { std::fs::rename(&staged, dir.join(name)) } else { std::fs::remove_file(&staged) };
            could_stop_here();
            if let Err(err) = result {
                eprintln!("keypulse: couldn't finish restoring {name}: {err}");
                done = false;
            }
        }
        if is_ready && done {
            let _ = std::fs::remove_file(ready);
            could_stop_here();
        }
        done
    }

    /// Where the copy of what the last restore replaced is, if there is one.
    pub fn before_restore(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join(BEFORE_RESTORE)).filter(|path| path.exists())
    }

    /// Takes something the user cleared or hid out of the copy from the last restore too, or it
    /// would still be readable there and come back with an undo. If it can't be, the copy goes.
    pub fn edit_before_restore(&self, edit: impl Fn(&mut Contents)) {
        let Some(dir) = &self.dir else { return };
        let _lock = BEFORE_RESTORE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // One that couldn't be put in place yet ([`Store::finish_restore`]) would be the newer.
        for path in [dir.join(BEFORE_RESTORE), dir.join(format!("{BEFORE_RESTORE}.restore"))].iter().filter(|path| path.exists()) {
            let edited = backup::read(path).and_then(|mut copy| {
                edit(&mut copy.contents);
                write_whole(path, &backup::encode(&copy.contents, &copy.made_on)?).map_err(|err| err.to_string())
            });
            if let Err(err) = edited {
                eprintln!("keypulse: removing {}, which couldn't be edited: {err}", path.display());
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.read_with(name, |bytes| serde_json::from_slice(bytes))
    }

    fn read_with<T, E: std::fmt::Display>(&self, name: &str, parse: impl Fn(&[u8]) -> Result<T, E>) -> Option<T> {
        let path = self.dir.as_ref()?.join(name);
        let bytes = read_file(&path).unwrap_or_else(|err| {
            eprintln!("keypulse: couldn't read {}: {err}", path.display());
            None
        })?;
        match parse(&bytes) {
            Ok(value) => Some(value),
            Err(err) => {
                // Keep the unreadable file for inspection rather than overwriting it.
                eprintln!("keypulse: {} is unreadable ({err}); starting fresh", path.display());
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                None
            }
        }
    }

    /// Saves a file whole ([`write_whole`]), so neither a crash nor a power cut leaves half of one.
    fn write<T: Serialize>(&self, name: &str, value: &T) -> std::io::Result<()> {
        self.write_with(name, value, true)
    }

    fn write_with<T: Serialize>(&self, name: &str, value: &T, pretty: bool) -> std::io::Result<()> {
        let Some(dir) = &self.dir else { return Ok(()) };
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let bytes = if pretty { serde_json::to_vec_pretty(value)? } else { serde_json::to_vec(value)? };
            write_whole(&dir.join(name), &bytes)?;
            // A restore that couldn't put its own in place: this is newer, so it mustn't later.
            let _ = std::fs::remove_file(dir.join(format!("{name}.restore")));
            Ok(())
        })();
        if let Err(err) = &result {
            eprintln!("keypulse: couldn't save {name}: {err}");
        }
        result
    }
}

/// Reads a file, or `None` if there isn't one. Tries for a couple of seconds, in case another
/// program (a backup, an antivirus) has it open.
fn read_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut tries = 1;
    loop {
        match std::fs::read(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) if tries == READ_TRIES => return Err(err),
            Err(_) => std::thread::sleep(READ_AGAIN),
        }
        tries += 1;
    }
}

/// Writes `bytes` to `path` whole or not at all: to a file beside it first, flushed to the disk,
/// which then takes its place.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    could_stop_here();
    let result = std::fs::File::create(&tmp)
        .inspect(|_| could_stop_here())
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .inspect(|()| could_stop_here())
        .and_then(|()| std::fs::rename(&tmp, path));
    could_stop_here();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Called between the steps of saving, for tests to see what a crash there would leave.
#[cfg(not(test))]
fn could_stop_here() {}
#[cfg(test)]
use tests::could_stop_here;

#[cfg(test)]
pub mod tests {
    use super::*;

    thread_local!(static STOPS: std::cell::RefCell<Option<(PathBuf, Vec<PathBuf>)>> = const { std::cell::RefCell::new(None) });

    pub fn could_stop_here() {
        STOPS.with_borrow_mut(|stops| {
            let Some((dir, copies)) = stops else { return };
            let copy = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&copy).unwrap();
            for file in std::fs::read_dir(dir).unwrap().flatten() {
                std::fs::copy(file.path(), copy.join(file.file_name())).unwrap();
            }
            copies.push(copy);
        });
    }

    /// Runs `save`, and returns copies of `dir` as it was at every step on the way.
    pub fn every_stop(dir: &Path, save: impl FnOnce()) -> Vec<PathBuf> {
        STOPS.set(Some((dir.to_owned(), Vec::new())));
        save();
        could_stop_here();
        STOPS.take().unwrap().1
    }

    #[test]
    fn endpoint_requires_https_except_locally() {
        let with = |endpoint: &str| Config { endpoint: endpoint.into(), ..Config::default() };
        assert_eq!(with(" https://x.dev/v1/ingest ").endpoint_url(), Some("https://x.dev/v1/ingest"));
        assert!(Config::default().endpoint_url().is_some());
        assert_eq!(with("http://localhost:5173/v1/ingest").endpoint_url(), Some("http://localhost:5173/v1/ingest"));
        for local in ["http://localhost", "http://127.0.0.1:8787/v1/ingest", "http://[::1]/v1/ingest", "http://localhost?a"] {
            assert_eq!(with(local).endpoint_url(), Some(local));
        }
        for remote in ["http://x.workers.dev", "http://localhost.example.com/v1/ingest", "http://127.0.0.1.example.com", "http://localhost:x@example.com/", "http://localhost:80@example.com"] {
            assert_eq!(with(remote).endpoint_url(), None, "{remote}");
        }
        assert_eq!(with("").endpoint_url(), None);
    }

    #[test]
    fn saved_state_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let mut saved = Saved { batch_started_at: 42, ..Saved::default() };
        saved.pending.keys_total = 7;
        store.save_saved(&saved);
        let back = store.load_saved();
        assert_eq!(back.batch_started_at, 42);
        assert_eq!(back.pending.keys_total, 7);

        std::fs::write(dir.join("state.json"), b"{not json").unwrap();
        assert_eq!(store.load_saved().batch_started_at, 0);
        assert!(dir.join("state.json.bad").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_saved_often_are_compact() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let grid = crate::heatmap::Grid { cols: 2, rows: 1, clicks: vec![1, 2], dwell_ms: vec![3, 4] };
        let heat = HeatSaved { displays: [("1920x1080@0,0".to_owned(), grid)].into() };
        store.save_saved(&Saved::default());
        store.save_heat(&heat);
        store.save_words(&WordStats::default());
        for name in ["state.json", "heatmap.json", "words.json"] {
            assert!(!std::fs::read_to_string(dir.join(name)).unwrap().contains('\n'), "{name}");
        }
        assert_eq!(store.load_heat().displays, heat.displays);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cant_be_read_isnt_a_first_run() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        assert_eq!(store.check_readable(), Ok(()), "nothing there yet");
        store.save_saved(&Saved::default());
        assert_eq!(store.check_readable(), Ok(()));
        std::fs::create_dir_all(dir.join("days.json")).unwrap(); // Reading a folder fails, like a locked file.
        assert!(store.check_readable().unwrap_err().contains("days.json"));
        assert!(!store.save_days(&DaysSaved::default()), "and a save that fails says so");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overrides_are_never_saved() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let plain = Store::at(dir.clone());
        let mine = Config { endpoint: "https://mine.example/v1/ingest".into(), push_every_keys: 777, ..plain.load_config() };
        plain.save_config(&mine).unwrap();
        let store = Store { overrides: Overrides { endpoint: Some("http://localhost:5173/v1/ingest".into()), push_every_keys: Some(10) }, ..plain.clone() };
        let mut config = store.load_config();
        assert_eq!((config.endpoint.as_str(), config.push_every_keys), ("http://localhost:5173/v1/ingest", 10));
        config.track_apps = true;
        store.save_config(&config).unwrap();
        assert_eq!(plain.load_config(), Config { track_apps: true, ..mine.clone() });
        config.push_every_keys = 20;
        store.save_config(&config).unwrap();
        assert_eq!(plain.load_config().push_every_keys, 20, "changed by hand since, so it's saved");

        plain.save_config(&Config { device_name: " ".into(), ..mine }).unwrap();
        assert_eq!(plain.load_config().device_name, Config::default().device_name, "left blank by an older version");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn excluded_apps_are_saved_with_the_settings() {
        let mut config = Config { track_apps: true, ..Config::default() };
        config.excluded_apps.set("game.exe", true);
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains(r#""excluded_apps":["game.exe"]"#), "{json}");
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), config);

        let read = |json: &str| serde_json::from_str::<Config>(json).unwrap();
        assert!(read("{}").excluded_apps.is_empty(), "saved by an older version");
        assert!(read(r#"{"excluded_apps":[" Game.EXE "]}"#).excluded_apps.covers("game.exe"), "edited by hand");
        let odd = read(r#"{"track_apps":true,"excluded_apps":7}"#);
        assert!(odd.track_apps && odd.excluded_apps.is_empty(), "one odd setting doesn't reset the rest");
    }

    #[test]
    fn window_spot_is_taken_once() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        let placement = rune::WindowPlacement {
            position: (-1500, 40),
            content_size: (1650, 690),
            scale: 1.5,
            maximized: true,
            restore: Some(((-1400, 80), (1650, 690))),
            ..rune::WindowPlacement::default()
        };
        store.save_window(&placement);
        let back = store.take_window().unwrap();
        assert_eq!((back.position, back.content_size, back.scale), (placement.position, placement.content_size, placement.scale));
        assert_eq!((back.maximized, back.restore), (true, placement.restore));
        assert!(store.take_window().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_restore_finishes_at_the_next_start_or_never_began() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let get = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        put("state.json", "old");
        put("days.json", "old");

        // Stopped while the new files were being written: the old ones stay.
        put("state.json.restore", "new");
        store.finish_restore();
        assert_eq!((get("state.json"), get("state.json.restore")), (Some("old".into()), None));

        // Stopped after they all were, with one already in place: the rest follow.
        put("state.json", "new");
        put("days.json.restore", "new");
        put(RESTORE_READY, "");
        store.finish_restore();
        assert_eq!((get("state.json"), get("days.json")), (Some("new".into()), Some("new".into())));
        assert_eq!((get("days.json.restore"), get(RESTORE_READY)), (None, None));

        // One that couldn't be put in place, saved again since: the later save wins.
        put("state.json.restore", "restored");
        put(RESTORE_READY, "");
        store.save_saved(&Saved { batch_started_at: 7, ..Saved::default() });
        store.finish_restore();
        assert_eq!(store.load_saved().batch_started_at, 7);

        store.replace_all(&[("state.json", b"{}".to_vec()), ("days.json", b"{}".to_vec())]).unwrap();
        assert_eq!((get("state.json"), get("days.json")), (Some("{}".into()), Some("{}".into())));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "nothing left over");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clearing_reaches_the_copy_from_the_last_restore() {
        let dir = std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()));
        let store = Store::at(dir.clone());
        store.edit_before_restore(|_| unreachable!("there's no copy"));
        let copy = Contents { words: Some(WordStats::new(1)), hidden_words: 2, ..Contents::default() };
        let copy = backup::encode(&copy, "2026-12-24").unwrap();
        store.replace_all(&[(BEFORE_RESTORE, copy.clone())]).unwrap();
        let staged = dir.join(format!("{BEFORE_RESTORE}.restore"));
        std::fs::write(&staged, copy).unwrap(); // Another, waiting to be put in place.
        store.edit_before_restore(|copy| copy.words = None);
        for path in [store.before_restore().unwrap(), staged] {
            let copy = backup::read(&path).unwrap().contents;
            assert!(copy.words.is_none());
            assert_eq!(copy.hidden_words, 2, "the rest stays");
        }

        std::fs::write(dir.join(BEFORE_RESTORE), "unreadable").unwrap();
        store.edit_before_restore(|_| ());
        assert!(store.before_restore().is_none(), "better gone than still holding what was cleared");
        let _ = std::fs::remove_dir_all(dir);
    }
}
