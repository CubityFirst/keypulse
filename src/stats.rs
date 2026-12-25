//! Counting: lock-free counters the input hook bumps, and the serialisable tallies and batches
//! they drain into.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, Ordering::SeqCst};
use std::sync::{Mutex, PoisonError, RwLock};

use rune::Live;
use serde::{Deserialize, Serialize};

use crate::exclude::ExcludedApps;
use crate::keyboard::{GLOW_COUNT, KEYS, MouseButton, OTHER};
use crate::shortcuts::Pressed;

/// Counts since the last batch was sealed. Every field is an atomic: the hook thread is
/// the only writer, and a reader that races it at most moves one event into the next batch.
pub struct Counters {
    keys: Box<[AtomicU64]>,
    other_keys: AtomicU64,
    keys_total: AtomicU64,
    buttons: [AtomicU64; 5],
    wheel: AtomicU64,
    hwheel: AtomicU64,
    distance_px: AtomicU64,
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            keys: KEYS.iter().map(|_| AtomicU64::new(0)).collect(),
            other_keys: AtomicU64::new(0),
            keys_total: AtomicU64::new(0),
            buttons: Default::default(),
            wheel: AtomicU64::new(0),
            hwheel: AtomicU64::new(0),
            distance_px: AtomicU64::new(0),
        }
    }
}

impl Counters {
    pub fn key(&self, index: Option<usize>) {
        match index {
            Some(i) => self.keys[i].fetch_add(1, Relaxed),
            None => self.other_keys.fetch_add(1, Relaxed),
        };
        // After the key's own count, so whoever sees this in `activity` finds that one too.
        self.keys_total.fetch_add(1, Release);
    }

    pub fn button(&self, button: MouseButton) {
        self.buttons[button as usize].fetch_add(1, Relaxed);
    }

    pub fn wheel(&self, notches: u64, horizontal: bool) {
        if horizontal { &self.hwheel } else { &self.wheel }.fetch_add(notches, Relaxed);
    }

    pub fn distance(&self, px: u64) {
        self.distance_px.fetch_add(px, Relaxed);
    }

    /// A cheap fingerprint that changes whenever anything is counted: the counters only grow, so
    /// their sum can't come back to what it was until [`Self::drain`] zeroes them. Take it before
    /// reading them, and what's counted in between changes the next one.
    pub fn activity(&self) -> u64 {
        let buttons: u64 = self.buttons.iter().map(|b| b.load(Relaxed)).sum();
        self.keys_total.load(Acquire)
            .wrapping_add(buttons)
            .wrapping_add(self.wheel.load(Relaxed))
            .wrapping_add(self.hwheel.load(Relaxed))
            .wrapping_add(self.distance_px.load(Relaxed))
    }

    /// Current counts, leaving the counters running.
    pub fn snapshot(&self) -> Tally {
        self.read(|c| c.load(Relaxed))
    }

    /// Current counts, resetting every counter to zero.
    pub fn drain(&self) -> Tally {
        self.read(|c| c.swap(0, Relaxed))
    }

    /// Adds a saved tally back in (pending counts restored at startup).
    pub fn restore(&self, tally: &Tally) {
        for (code, &n) in &tally.keys {
            match KEYS.iter().position(|k| k.code == code) {
                Some(i) => self.keys[i].fetch_add(n, Relaxed),
                None => self.other_keys.fetch_add(n, Relaxed),
            };
        }
        self.keys_total.fetch_add(tally.keys_total, Relaxed);
        let m = &tally.mouse;
        for (counter, n) in self.buttons.iter().zip([m.left, m.right, m.middle, m.back, m.forward]) {
            counter.fetch_add(n, Relaxed);
        }
        self.wheel.fetch_add(m.wheel, Relaxed);
        self.hwheel.fetch_add(m.hwheel, Relaxed);
        self.distance_px.fetch_add(m.distance_px, Relaxed);
    }

    fn read(&self, take: impl Fn(&AtomicU64) -> u64) -> Tally {
        let mut keys = BTreeMap::new();
        for (key, counter) in KEYS.iter().zip(self.keys.iter()) {
            let n = take(counter);
            if n > 0 {
                keys.insert(key.code.to_owned(), n);
            }
        }
        let other = take(&self.other_keys);
        if other > 0 {
            keys.insert(OTHER.to_owned(), other);
        }
        let [left, right, middle, back, forward] = self.buttons.each_ref().map(&take);
        Tally {
            keys_total: take(&self.keys_total),
            keys,
            mouse: MouseTally {
                left,
                right,
                middle,
                back,
                forward,
                wheel: take(&self.wheel),
                hwheel: take(&self.hwheel),
                distance_px: take(&self.distance_px),
            },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseTally {
    pub left: u64,
    pub right: u64,
    pub middle: u64,
    pub back: u64,
    pub forward: u64,
    /// Vertical wheel notches (120 delta units each), either direction.
    pub wheel: u64,
    /// Horizontal wheel notches.
    pub hwheel: u64,
    /// Pointer travel in physical pixels.
    pub distance_px: u64,
}

impl MouseTally {
    pub fn clicks(&self) -> u64 {
        self.left + self.right + self.middle + self.back + self.forward
    }

    pub fn add(&mut self, other: &MouseTally) {
        self.left += other.left;
        self.right += other.right;
        self.middle += other.middle;
        self.back += other.back;
        self.forward += other.forward;
        self.wheel += other.wheel;
        self.hwheel += other.hwheel;
        self.distance_px += other.distance_px;
    }
}

/// A set of counts: one batch, the pending counts, or lifetime totals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    pub keys_total: u64,
    /// Presses per key, by `KeyboardEvent.code`; only keys pressed at least once.
    pub keys: BTreeMap<String, u64>,
    pub mouse: MouseTally,
}

impl Tally {
    pub fn is_empty(&self) -> bool {
        self.keys_total == 0
            && self.mouse.clicks() == 0
            && self.mouse.wheel == 0
            && self.mouse.hwheel == 0
            && self.mouse.distance_px == 0
    }

    /// Whether anything was typed, clicked or scrolled. Pointer travel alone doesn't count:
    /// a bumped desk or a jittery sensor moves it while nobody is there.
    pub fn has_input(&self) -> bool {
        self.keys_total > 0 || self.mouse.clicks() > 0 || self.mouse.wheel > 0 || self.mouse.hwheel > 0
    }

    pub fn add(&mut self, other: &Tally) {
        self.keys_total += other.keys_total;
        for (code, n) in &other.keys {
            *self.keys.entry(code.clone()).or_default() += n;
        }
        self.mouse.add(&other.mouse);
    }

    /// What was counted since `earlier`, an older reading of the same counters.
    pub fn since(&self, earlier: &Tally) -> Tally {
        let keys = self
            .keys
            .iter()
            .map(|(code, &n)| (code.clone(), n.saturating_sub(earlier.keys.get(code).copied().unwrap_or(0))))
            .filter(|&(_, n)| n > 0)
            .collect();
        let (a, b) = (&self.mouse, &earlier.mouse);
        Tally {
            keys_total: self.keys_total.saturating_sub(earlier.keys_total),
            keys,
            mouse: MouseTally {
                left: a.left.saturating_sub(b.left),
                right: a.right.saturating_sub(b.right),
                middle: a.middle.saturating_sub(b.middle),
                back: a.back.saturating_sub(b.back),
                forward: a.forward.saturating_sub(b.forward),
                wheel: a.wheel.saturating_sub(b.wheel),
                hwheel: a.hwheel.saturating_sub(b.hwheel),
                distance_px: a.distance_px.saturating_sub(b.distance_px),
            },
        }
    }
}

/// Keypresses per foreground window handle and key while app tracking is on, until the sync
/// thread drains them and resolves each window to an app name. The hook thread holds the lock
/// only to bump one entry, and the sync thread only to swap the map out.
#[derive(Default)]
pub struct WindowCounts(Mutex<HashMap<(usize, Option<usize>), u64>>);

impl WindowCounts {
    /// One press of `key` (an index into [`crate::keyboard::KEYS`], `None` for keys it doesn't
    /// draw) in `window`.
    pub fn add(&self, window: usize, key: Option<usize>) {
        if let Ok(mut map) = self.0.lock() {
            *map.entry((window, key)).or_default() += 1;
        }
    }

    pub fn drain(&self) -> HashMap<(usize, Option<usize>), u64> {
        self.0.lock().map(|mut map| std::mem::take(&mut *map)).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SealReason {
    /// The keypress threshold was reached.
    Threshold,
    /// The time interval elapsed.
    Interval,
    /// Pushed by hand from the window or tray.
    Manual,
}

/// One upload: the counts between `started_at` and `ended_at` (Unix milliseconds).
/// `id` is generated once when the batch is sealed, so retries are idempotent on the Worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    pub app_version: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub reason: SealReason,
    #[serde(flatten)]
    pub tally: Tally,
    /// Keypresses per app (executable name), only while app tracking is on. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub apps: BTreeMap<String, u64>,
}

/// State shared by the hook thread, the sync thread and the UI.
pub struct Shared {
    pub counters: Counters,
    /// Glow level (0–1) per key, mouse button and the wheel; see [`crate::keyboard::GLOW_COUNT`].
    pub glows: Vec<Live<f32>>,
    /// Whether the window is on screen, not minimised and not behind a borderless one ([`crate::covered`]).
    /// Keys only light up while it is.
    pub visible: AtomicBool,
    /// Goes up each time the window is due what's new: every tick while it's `visible`, and now and then
    /// behind a borderless one. A count, so a thread that looks at its own pace can't miss one.
    pub showings: AtomicU64,
    /// The window is on the Screen page, the only one that draws the heatmap images.
    pub screen_open: AtomicBool,
    /// Advanced Tracking is on: key presses also go to the words thread ([`crate::words`]).
    pub advanced: AtomicBool,
    /// Bumped each time Advanced Tracking is switched, so the words thread drops the sentence
    /// in progress even if it's switched off and back on between its ticks.
    pub advanced_toggles: AtomicU64,
    /// Held while switching Advanced Tracking and while the words thread decides whether to
    /// count what's been typed, so text is never counted after the switch is turned off.
    pub advanced_switch: Mutex<()>,
    /// Whether counted presses are attributed to the foreground app (Settings, off by default).
    pub track_apps: AtomicBool,
    pub windows: WindowCounts,
    /// The apps left out of app tracking and Advanced Tracking. Never read on the hook thread.
    excluded: RwLock<ExcludedApps>,
    /// Whether shortcuts are counted (Settings, off by default).
    pub track_shortcuts: AtomicBool,
    pub shortcuts: Pressed,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            counters: Counters::default(),
            glows: (0..GLOW_COUNT).map(|_| Live::new(0.0)).collect(),
            visible: AtomicBool::new(false),
            showings: AtomicU64::new(0),
            screen_open: AtomicBool::new(false),
            advanced: AtomicBool::new(false),
            advanced_toggles: AtomicU64::new(0),
            advanced_switch: Mutex::new(()),
            track_apps: AtomicBool::new(false),
            windows: WindowCounts::default(),
            excluded: RwLock::default(),
            track_shortcuts: AtomicBool::new(false),
            shortcuts: Pressed::default(),
        }
    }
}

impl Shared {
    /// Whether `app` (executable name, lower case, or [`crate::input::UNKNOWN_APP`]) is left out of
    /// everything kept per app: a password manager, or one excluded in Settings. Not for the hook
    /// thread, which mustn't wait for a lock.
    pub fn excludes(&self, app: &str) -> bool {
        self.excluded.read().unwrap_or_else(PoisonError::into_inner).covers(app)
    }

    /// Replaces the excluded apps, from the very next press. Advanced Tracking drops what was
    /// being typed and what it hasn't read yet, as when it's switched, in case it was in one.
    pub fn set_excluded(&self, apps: ExcludedApps) {
        let _switch = self.advanced_switch.lock().unwrap_or_else(PoisonError::into_inner);
        *self.excluded.write().unwrap_or_else(PoisonError::into_inner) = apps;
        self.advanced_toggles.fetch_add(1, SeqCst);
    }

    /// Lights a glow and holds it until [`Self::release`].
    pub fn press(&self, glow: usize) {
        if self.visible.load(Relaxed) {
            self.glows[glow].set(1.0);
        }
    }

    /// Lets a glow fade out. Always runs, so a key released while hidden never stays lit.
    pub fn release(&self, glow: usize) {
        self.glows[glow].set(0.0);
    }

    /// A brief flash for events with no release (wheel notches).
    pub fn flash(&self, glow: usize) {
        if self.visible.load(Relaxed) {
            self.glows[glow].pulse(1.0, 0.0, std::time::Duration::from_millis(90));
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard::index_of;

    #[test]
    fn drain_resets_and_restore_round_trips() {
        let c = Counters::default();
        c.key(index_of("KeyA"));
        c.key(index_of("KeyA"));
        c.key(None);
        c.button(MouseButton::Left);
        c.wheel(3, false);
        c.distance(140);

        let tally = c.drain();
        assert_eq!(tally.keys_total, 3);
        assert_eq!(tally.keys["KeyA"], 2);
        assert_eq!(tally.keys[OTHER], 1);
        assert_eq!(tally.mouse.left, 1);
        assert_eq!(tally.mouse.wheel, 3);
        assert!(c.snapshot().is_empty());

        c.restore(&tally);
        assert_eq!(c.snapshot(), tally);
    }

    #[test]
    fn pointer_travel_alone_is_not_input() {
        let mut travel = Tally::default();
        travel.mouse.distance_px = 3;
        assert!(!travel.is_empty());
        assert!(!travel.has_input());

        let mut key = travel.clone();
        key.keys_total = 1;
        let mut click = travel.clone();
        click.mouse.left = 1;
        let mut scroll = travel.clone();
        scroll.mouse.hwheel = 1;
        for t in [key, click, scroll] {
            assert!(t.has_input(), "{t:?}");
        }
    }

    #[test]
    fn batch_json_is_flat() {
        let mut tally = Tally { keys_total: 1, ..Tally::default() };
        tally.keys.insert("Space".into(), 1);
        let batch = Batch {
            id: "b".into(),
            device_id: "d".into(),
            device_name: "pc".into(),
            app_version: "0.1.0".into(),
            started_at: 1,
            ended_at: 2,
            reason: SealReason::Threshold,
            tally,
            apps: BTreeMap::new(),
        };
        let json = serde_json::to_value(&batch).unwrap();
        assert_eq!(json["keys_total"], 1);
        assert_eq!(json["keys"]["Space"], 1);
        assert_eq!(json["mouse"]["left"], 0);
        assert_eq!(json["reason"], "threshold");
        assert!(json.get("apps").is_none(), "no apps field unless app tracking added some");
        let back: Batch = serde_json::from_value(json).unwrap();
        assert_eq!(back, batch);

        let mut with_apps = batch;
        with_apps.apps.insert("code.exe".into(), 1);
        let json = serde_json::to_value(&with_apps).unwrap();
        assert_eq!(json["apps"]["code.exe"], 1);
        assert_eq!(serde_json::from_value::<Batch>(json).unwrap(), with_apps);
    }
}
