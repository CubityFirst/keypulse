//! Exporting, backing up and restoring what's been counted (Settings › Data).
//!
//! An export is a CSV for a spreadsheet: [`Table::Days`] or [`Table::Apps`].
//!
//! A backup is one file holding [`Contents`]. Its first line is a small JSON header with a
//! checksum of the rest, so a cut-off or altered file is refused before anything is touched. The
//! upload token and the hidden words are never in it: they're kept out of files on purpose
//! ([`crate::store`]). The words, phrases and sentences are only in it when asked for.
//!
//! The sync thread makes backups and restores them ([`crate::sync`]), as it owns most of what's in
//! them; the words thread hands over and takes back its counts ([`crate::words::Command`]).
//! [`crate::store::Store::replace_all`] swaps the files all together or not at all.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::heatmap::HeatSaved;
use crate::history::{self, Day, DaysSaved, DaysView};
use crate::stats::{Batch, Tally};
use crate::store::{Config, Saved};
use crate::words::WordStats;

/// File name extension of a backup.
pub const EXTENSION: &str = "keypulse-backup";

/// Bumped when older versions could no longer read a backup.
const FORMAT: u32 = 1;

/// Far more than years of counts take. Anything larger isn't a backup, so it isn't read in.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// The first line of a backup.
#[derive(Serialize, Deserialize)]
struct Header {
    keypulse_backup: u32,
    app_version: String,
    /// The local day it was made, `YYYY-MM-DD`.
    made_on: String,
    /// Of everything after this line, in hex.
    sha256: String,
}

/// What a backup holds. Anything added to these types is backed up with them. Something new that's
/// saved in a file of its own needs a field here, as an `Option` so older backups still load.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Contents {
    /// All of them, though only some are restored ([`Config::restoring`]).
    pub config: Config,
    /// Every count ever. Counts are sealed into a batch before a backup, so none are pending.
    pub lifetime: Tally,
    /// Batches that hadn't uploaded yet. The server knows each by its id, so one that has since
    /// uploaded isn't counted twice.
    pub unsent: Vec<Batch>,
    pub days: DaysSaved,
    pub heat: HeatSaved,
    /// Advanced Tracking's counts, only when asked for: anyone with the file can read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<WordStats>,
    /// How many words were hidden. Only the number: the words may be from a password.
    #[serde(default)]
    pub hidden_words: usize,
}

/// A backup that's been read and checked.
#[derive(Clone, Debug)]
pub struct Backup {
    /// The local day it was made, `YYYY-MM-DD`.
    pub made_on: String,
    pub contents: Contents,
}

impl Contents {
    /// How many days have counts, with the first and last of them.
    pub fn days_kept(&self) -> Option<(usize, String, String)> {
        let days = &self.days.days;
        Some((days.len(), days.keys().next()?.clone(), days.keys().next_back()?.clone()))
    }

    /// Drops everything kept per app for `app`.
    pub fn forget_app(&mut self, app: &str) {
        self.days.apps.values_mut().for_each(|day| day.retain(|name| name != app));
        self.days.app_keys.values_mut().for_each(|day| day.retain(|name| name != app));
        self.days.apps.retain(|_, day| !day.is_empty());
        self.days.app_keys.retain(|_, day| !day.is_empty());
        self.unsent.iter_mut().for_each(|batch| _ = batch.apps.remove(app));
    }

    /// `current` (this computer's state, just sealed) after restoring this. Its upload queue
    /// stays, joined by batches from the backup that never uploaded. With app tracking off in
    /// `config` (this computer's), those go without their app names.
    pub fn restore_state(&self, current: &Saved, config: &Config) -> Saved {
        let mut outbox = current.outbox.clone();
        for batch in &self.unsent {
            let known = current.outbox.iter().chain(&current.rejected).any(|b| b.id == batch.id);
            // The queue goes oldest first, so one sealed here before the last push has uploaded.
            // The server would ignore it, unless the account changed or was cleared since.
            let sent = batch.device_id == config.device_id && current.last_push_at.is_some_and(|at| at >= batch.ended_at);
            if known || sent {
                continue;
            }
            let mut batch = batch.clone();
            if !config.track_apps {
                batch.apps.clear();
            }
            outbox.push(batch);
        }
        // The days come from the backup too, today's included.
        Saved { lifetime: self.lifetime.clone(), pending: Tally::default(), pending_apps: Default::default(), recent_days: DaysSaved::default(), outbox, ..current.clone() }
    }
}

/// Encodes `contents` as a backup file made on `made_on` (`YYYY-MM-DD`).
pub fn encode(contents: &Contents, made_on: &str) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(contents).map_err(|err| err.to_string())?;
    let header = Header {
        keypulse_backup: FORMAT,
        app_version: env!("CARGO_PKG_VERSION").into(),
        made_on: made_on.into(),
        sha256: checksum(&body),
    };
    let mut file = serde_json::to_vec(&header).map_err(|err| err.to_string())?;
    file.push(b'\n');
    file.extend(body);
    Ok(file)
}

/// Reads a backup file and checks it. Slow for a big one, so call it off the UI thread.
pub fn read(path: &std::path::Path) -> Result<Backup, String> {
    let size = std::fs::metadata(path).map_err(|err| format!("Couldn't open the file: {err}"))?.len();
    if size > MAX_BYTES {
        return Err(NOT_A_BACKUP.into());
    }
    decode(&std::fs::read(path).map_err(|err| format!("Couldn't read the file: {err}"))?)
}

const NOT_A_BACKUP: &str = "That isn't a keypulse backup.";

fn decode(file: &[u8]) -> Result<Backup, String> {
    let (header, body) = file.iter().position(|&b| b == b'\n').map(|at| (&file[..at], &file[at + 1..])).ok_or(NOT_A_BACKUP)?;
    let header: Header = serde_json::from_slice(header).map_err(|_| NOT_A_BACKUP)?;
    // Even one this version can read may hold something it would drop.
    if header.keypulse_backup > FORMAT || version(&header.app_version) > version(env!("CARGO_PKG_VERSION")) {
        return Err(format!("That backup is from a newer keypulse ({}). Update keypulse, then restore it.", header.app_version));
    }
    if checksum(body) != header.sha256 {
        return Err("That backup is damaged or incomplete.".into());
    }
    let contents = serde_json::from_slice(body).map_err(|err| format!("That backup can't be read: {err}."))?;
    Ok(Backup { made_on: header.made_on, contents })
}

fn checksum(body: &[u8]) -> String {
    Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect()
}

/// `1.2.3` as numbers to compare.
fn version(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+']).map_while(|part| part.parse().ok()).collect()
}

/// What a CSV export holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    /// A row per day with counts: keys, clicks, scroll and pointer travel.
    Days,
    /// A row per app per day: how many keys were pressed in it.
    Apps,
}

impl Table {
    pub fn file_name(self, today: Day) -> String {
        let what = match self {
            Table::Days => "days",
            Table::Apps => "apps",
        };
        format!("keypulse-{what}-{}.csv", history::format(today))
    }

    pub fn csv(self, view: &DaysView) -> String {
        match self {
            Table::Days => days_csv(view),
            Table::Apps => apps_csv(view),
        }
    }
}

fn days_csv(view: &DaysView) -> String {
    let mut csv = "date,keys,clicks,scroll,travel_px,travel_m\r\n".to_owned();
    let mut days = (*view.past).clone();
    if !view.current.is_empty() {
        days.insert(view.today, (&view.current).into());
    }
    for (day, t) in days {
        let (m, px) = (&t.mouse, t.mouse.distance_px);
        let row = format!("{},{},{},{},{px},{:.1}\r\n", history::format(day), t.keys_total, m.clicks(), m.wheel + m.hwheel, crate::view::metres(px));
        csv.push_str(&row);
    }
    csv
}

fn apps_csv(view: &DaysView) -> String {
    // Marked as UTF-8, or Excel garbles app names that aren't in English.
    let mut csv = "\u{feff}date,app,keys\r\n".to_owned();
    let mut days = (*view.apps_past).clone();
    if !view.apps_current.is_empty() {
        days.insert(view.today, (&view.apps_current).into());
    }
    for (day, apps) in days {
        for (app, n) in apps.iter() {
            csv.push_str(&format!("{},{},{n}\r\n", history::format(day), csv_field(app)));
        }
    }
    csv
}

/// `text` quoted when it has to be: a file name can hold a comma.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\r', '\n']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn tally(keys: u64) -> Tally {
        let mut t = Tally { keys_total: keys, ..Tally::default() };
        t.keys.insert("KeyA".into(), keys);
        (t.mouse.left, t.mouse.right, t.mouse.wheel, t.mouse.hwheel, t.mouse.distance_px) = (3, 1, 6, 2, 11_000);
        t
    }

    #[test]
    fn backups_round_trip_and_bad_ones_are_refused() {
        let mut contents = Contents { lifetime: tally(9), hidden_words: 2, ..Contents::default() };
        contents.config.push_every_hours = 0.1 + 0.2;
        contents.days.days = [("2026-01-02".to_owned(), (&tally(4)).into()), ("2026-03-04".to_owned(), (&tally(5)).into())].into();
        let file = encode(&contents, "2026-12-24").unwrap();
        let back = decode(&file).unwrap();
        assert_eq!(back.made_on, "2026-12-24");
        assert_eq!(serde_json::to_string(&back.contents).unwrap(), serde_json::to_string(&contents).unwrap());
        assert_eq!(back.contents.days_kept(), Some((2, "2026-01-02".into(), "2026-03-04".into())));
        assert!(!String::from_utf8(file.clone()).unwrap().contains("\"words\""), "only when asked for");

        let refused = |file: &[u8]| decode(file).unwrap_err();
        assert!(refused(&file[..file.len() - 1]).contains("damaged"));
        let mut changed = file.clone();
        *changed.last_mut().unwrap() = b' ';
        assert!(refused(&changed).contains("damaged"));
        for other in [&b""[..], b"{}", b"{}\n{}", b"date,keys\r\n", &[0xff, b'\n', 0]] {
            assert_eq!(refused(other), NOT_A_BACKUP);
        }
        let text = String::from_utf8(file).unwrap();
        let newer = text.replacen(concat!("\"app_version\":\"", env!("CARGO_PKG_VERSION")), "\"app_version\":\"99.0.0", 1);
        assert!(refused(newer.as_bytes()).contains("newer keypulse (99.0.0)"));
        assert!(version("0.1.10") > version("0.1.9"));
    }

    #[test]
    fn an_app_can_be_forgotten() {
        let apps = |names: &[&str]| names.iter().map(|&name| (name.to_owned(), 2)).collect::<std::collections::BTreeMap<_, _>>();
        let mut contents = Contents::default();
        contents.days.apps = [("2026-01-02".to_owned(), (&apps(&["game.exe", "code.exe"])).into()), ("2026-01-03".to_owned(), (&apps(&["game.exe"])).into())].into();
        contents.days.app_keys = [("2026-01-02".to_owned(), (&history::AppKeys::from([("game.exe".to_owned(), apps(&["KeyW"]))])).into())].into();
        contents.unsent.push(Batch {
            id: "b".into(),
            device_id: "d".into(),
            device_name: "pc".into(),
            app_version: "0.1.8".into(),
            started_at: 1,
            ended_at: 2,
            reason: crate::stats::SealReason::Manual,
            tally: tally(4),
            apps: apps(&["game.exe", "code.exe"]),
        });
        contents.forget_app("game.exe");
        let json = serde_json::to_string(&contents).unwrap();
        assert!(!json.contains("game.exe") && json.contains("code.exe"), "{json}");
        assert_eq!(contents.days.apps.len(), 1, "a day with no other app goes too");
        assert_eq!(contents.unsent[0].tally, tally(4), "its keys still count");
    }

    #[test]
    fn csvs_have_a_row_per_day_and_per_app() {
        let (first, today) = (history::parse("2026-12-23").unwrap(), history::parse("2026-12-24").unwrap());
        let view = DaysView {
            past: Arc::new([(first, (&tally(4)).into())].into()),
            today,
            current: tally(5),
            apps_past: Arc::new([(first, (&history::AppCounts::from([("a, b.exe".to_owned(), 1), ("code.exe".to_owned(), 3)])).into())].into()),
            ..DaysView::default()
        };
        let days = "date,keys,clicks,scroll,travel_px,travel_m\r\n2026-12-23,4,4,8,11000,2.5\r\n2026-12-24,5,4,8,11000,2.5\r\n";
        assert_eq!(Table::Days.csv(&view), days);
        assert_eq!(Table::Apps.csv(&view), "\u{feff}date,app,keys\r\n2026-12-23,\"a, b.exe\",1\r\n2026-12-23,code.exe,3\r\n");
        assert_eq!(Table::Days.file_name(today), "keypulse-days-2026-12-24.csv");
        assert_eq!(Table::Days.csv(&DaysView::default()).lines().count(), 1, "just the header");
    }
}
