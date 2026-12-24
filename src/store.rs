//! Settings and saved counts on disk, and the ingest token in the OS credential store.
//!
//! Files live in `%APPDATA%\keypulse` on Windows (`$XDG_CONFIG_HOME/keypulse` or
//! `~/.config/keypulse` elsewhere); `KEYPULSE_DATA_DIR` overrides the location. Headless runs
//! (`--snap`, tests) get a store with no directory and never touch disk.

use std::path::{Path, PathBuf};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
            device_name: std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_else(|_| "this computer".into()),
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
        let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"];
        (url.starts_with("https://") && url.len() > 8 || local.iter().any(|p| url.starts_with(p))).then_some(url)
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

#[derive(Clone, Debug)]
pub struct Store {
    dir: Option<PathBuf>,
}

impl Store {
    pub fn open(headless: bool) -> Self {
        if headless {
            return Self { dir: None };
        }
        let dir = std::env::var_os("KEYPULSE_DATA_DIR").map(PathBuf::from).or_else(|| {
            let base = if cfg!(windows) {
                std::env::var_os("APPDATA").map(PathBuf::from)
            } else {
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
            };
            base.map(|b| b.join("keypulse"))
        });
        Self { dir }
    }

    /// The data folder; `None` in headless runs.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    #[cfg(test)]
    pub fn at(dir: PathBuf) -> Self {
        Self { dir: Some(dir) }
    }

    /// Loads settings, creating and saving a device id on first run. Environment variables
    /// `KEYPULSE_ENDPOINT` and `KEYPULSE_PUSH_EVERY_KEYS` override the file (handy for dev).
    pub fn load_config(&self) -> Config {
        let mut config: Config = self.read("config.json").unwrap_or_default();
        if config.device_id.is_empty() {
            config.device_id = uuid::Uuid::new_v4().to_string();
            self.save_config(&config);
        }
        if let Ok(endpoint) = std::env::var("KEYPULSE_ENDPOINT") {
            config.endpoint = endpoint;
        }
        if let Some(n) = std::env::var("KEYPULSE_PUSH_EVERY_KEYS").ok().and_then(|v| v.parse().ok()) {
            config.push_every_keys = n;
        }
        config
    }

    pub fn save_config(&self, config: &Config) {
        self.write("config.json", config);
    }

    pub fn load_saved(&self) -> Saved {
        self.read("state.json").unwrap_or_default()
    }

    pub fn save_saved(&self, saved: &Saved) {
        self.write("state.json", saved);
    }

    /// The click and hover heatmaps. Kept apart from `state.json`, which they would dwarf,
    /// and never uploaded.
    pub fn load_heat(&self) -> HeatSaved {
        self.read("heatmap.json").unwrap_or_default()
    }

    pub fn save_heat(&self, heat: &HeatSaved) {
        self.write("heatmap.json", heat);
    }

    /// Counts per day, for the keyboard heatmap's date ranges. Never uploaded. Written compact:
    /// it grows by a day at a time and is rewritten on every save.
    pub fn load_days(&self) -> DaysSaved {
        self.read("days.json").unwrap_or_default()
    }

    pub fn save_days(&self, days: &DaysSaved) {
        self.write_with("days.json", days, false);
    }

    /// Where the window was when Restart to update was pressed, so the new version opens there.
    /// Read once: the file goes as soon as it's taken, so later launches open where they would.
    pub fn take_window(&self) -> Option<rune::WindowPlacement> {
        let spot: WindowSpot = self.read("window.json")?;
        self.clear_window();
        Some(spot.into())
    }

    pub fn save_window(&self, placement: &rune::WindowPlacement) {
        self.write("window.json", &WindowSpot::from(placement));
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
            Some(account) => self.write("account.json", account),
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
        if let Ok(token) = std::env::var("KEYPULSE_TOKEN") {
            return Some(token).filter(|t| !t.is_empty());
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

    pub fn save_words(&self, words: &WordStats) {
        self.write("words.json", words);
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

    fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        let path = self.dir.as_ref()?.join(name);
        let bytes = std::fs::read(&path).ok()?;
        match serde_json::from_slice(&bytes) {
            Ok(value) => Some(value),
            Err(err) => {
                // Keep the unreadable file for inspection rather than overwriting it.
                eprintln!("keypulse: {} is unreadable ({err}); starting fresh", path.display());
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                None
            }
        }
    }

    /// Writes via a temporary file and a rename, so a crash never leaves half a file.
    fn write<T: Serialize>(&self, name: &str, value: &T) {
        self.write_with(name, value, true);
    }

    fn write_with<T: Serialize>(&self, name: &str, value: &T, pretty: bool) {
        let Some(dir) = &self.dir else { return };
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join(format!("{name}.tmp"));
            let bytes = if pretty { serde_json::to_vec_pretty(value)? } else { serde_json::to_vec(value)? };
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, dir.join(name))
        })();
        if let Err(err) = result {
            eprintln!("keypulse: couldn't save {name}: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_requires_https_except_locally() {
        let with = |endpoint: &str| Config { endpoint: endpoint.into(), ..Config::default() };
        assert_eq!(with(" https://x.dev/v1/ingest ").endpoint_url(), Some("https://x.dev/v1/ingest"));
        assert!(Config::default().endpoint_url().is_some());
        assert_eq!(with("http://localhost:5173/v1/ingest").endpoint_url(), Some("http://localhost:5173/v1/ingest"));
        assert_eq!(with("http://x.workers.dev").endpoint_url(), None);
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
}
