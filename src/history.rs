//! Counts per local calendar day, so the keyboard heatmap can show today, yesterday, the last
//! week or month, or any span of days ([`Range`]), and the Trends page can chart them
//! ([`crate::trends`]).
//!
//! The sync thread credits whatever was counted since its last look to the current day
//! ([`DayLog::credit`]), so counts land on the day they happened even when a batch spans
//! midnight. They're never uploaded. Day-by-day counts start the first time this version runs;
//! "All time" uses the lifetime totals, which go back further.
//!
//! `days.json` holds every day, so it's only written when one that's over changes: a day ends, or
//! something is cleared. Until then `state.json` holds the days that changed since, normally just
//! today ([`DayLog::unfiled`]), and its copy of a day replaces the one in `days.json`.
//!
//! With app tracking on, the keys pressed in each app are kept per day too
//! ([`DayLog::credit_apps`]), for the Apps page. They start the first time a version with that
//! page runs; older days are only on the site. Which keys were pressed in each app is kept as
//! well, for the keyboard heatmap of one app. That starts later still, the first time a version
//! with that picker runs, and is never uploaded.
//!
//! With shortcut counting on, how often each shortcut was pressed is kept per day as well
//! ([`DayLog::credit_shortcuts`]), and never uploaded.
//!
//! Days that are over are held packed ([`crate::packed`]), each on its own, so there's little to hold
//! and next to nothing to copy when one is added.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::input;
use crate::packed::{Packed, Value};
use crate::stats::{MouseTally, Tally};

/// Days since 1970-01-01.
pub type Day = i64;

/// Keys pressed per app, by executable name (`code.exe`).
pub type AppCounts = BTreeMap<String, u64>;

/// Presses of each key per app: executable name, then `KeyboardEvent.code`. Only keys the
/// keyboard draws.
pub type AppKeys = BTreeMap<String, BTreeMap<String, u64>>;

/// Presses per shortcut, as [`crate::shortcuts`] writes them: `Ctrl+KeyC`.
pub type ShortcutCounts = BTreeMap<String, u64>;

/// A [`Tally`] of a day that's over, packed. It's saved just as a [`Tally`] is.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PastTally {
    pub keys_total: u64,
    pub keys: Packed<u64>,
    pub mouse: MouseTally,
}

impl From<&Tally> for PastTally {
    fn from(t: &Tally) -> Self {
        Self { keys_total: t.keys_total, keys: (&t.keys).into(), mouse: t.mouse.clone() }
    }
}

impl PastTally {
    fn open(&self) -> Tally {
        Tally { keys_total: self.keys_total, keys: self.keys.open(), mouse: self.mouse.clone() }
    }
}

/// [`AppCounts`] or [`ShortcutCounts`] of a day that's over.
pub type PastCounts = Packed<u64>;

/// [`AppKeys`] of a day that's over.
pub type PastAppKeys = Packed<Packed<u64>>;

/// Which days the keyboard heatmap covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Today,
    Yesterday,
    /// The last 7 days, today included.
    Week,
    /// The last 30 days, today included.
    Month,
    /// Lifetime totals, from before day-by-day counts began too.
    AllTime,
    /// From one day to another, both included.
    Custom,
}

impl Range {
    pub const EVERY: [Range; 6] = [Range::Today, Range::Yesterday, Range::Week, Range::Month, Range::AllTime, Range::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Range::Today => "Today",
            Range::Yesterday => "Yesterday",
            Range::Week => "Week",
            Range::Month => "Month",
            Range::AllTime => "All",
            Range::Custom => "Custom",
        }
    }

    /// The first and last day covered, or `None` for all time. `custom` is the picked span.
    pub fn span(self, today: Day, custom: (Day, Day)) -> Option<(Day, Day)> {
        match self {
            Range::Today => Some((today, today)),
            Range::Yesterday => Some((today - 1, today - 1)),
            Range::Week => Some((today - 6, today)),
            Range::Month => Some((today - 29, today)),
            Range::AllTime => None,
            Range::Custom => Some((custom.0.min(custom.1), custom.0.max(custom.1))),
        }
    }
}

/// The contents of `days.json`: one tally per day, the keys pressed per app each day, and
/// which keys they were, and the shortcuts pressed, all keyed `YYYY-MM-DD`. Also the days in
/// `state.json` that aren't in there yet.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DaysSaved {
    pub days: BTreeMap<String, PastTally>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub apps: BTreeMap<String, PastCounts>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub app_keys: BTreeMap<String, PastAppKeys>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shortcuts: BTreeMap<String, PastCounts>,
}

/// [`DaysSaved`] with nothing packed, to check the packing against.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct DaysUnpacked {
    days: BTreeMap<String, Tally>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    apps: BTreeMap<String, AppCounts>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    app_keys: BTreeMap<String, AppKeys>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    shortcuts: BTreeMap<String, ShortcutCounts>,
}

impl DaysSaved {
    /// Reads `days.json`, and checks that packing it changed nothing: the next save replaces the
    /// file with what was read, so a mistake here would change old counts for good. An error keeps
    /// the file ([`crate::store::Store::load_days`]).
    pub fn read(file: &[u8]) -> Result<Self, String> {
        let days: Self = serde_json::from_slice(file).map_err(|err| err.to_string())?;
        // One keypulse wrote is written back just as it was. One edited by hand needn't be, so it's
        // compared with what it would be without packing, which takes far more memory.
        let unpacked = || serde_json::to_vec(&serde_json::from_slice::<DaysUnpacked>(file).ok()?).ok();
        if days.is_saved_as(file) || unpacked().is_some_and(|file| days.is_saved_as(&file)) { Ok(days) } else { Err("its counts changed when packed".into()) }
    }

    /// Whether saving these days gives exactly `file`. Compared while it's written, so it's never in
    /// memory twice.
    fn is_saved_as(&self, file: &[u8]) -> bool {
        struct Rest<'a>(&'a [u8]);
        impl std::io::Write for Rest<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.strip_prefix(bytes).ok_or(std::io::ErrorKind::InvalidData)?;
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut rest = Rest(file);
        serde_json::to_writer(&mut rest, self).is_ok() && rest.0.is_empty()
    }
}

impl DaysSaved {
    pub fn is_empty(&self) -> bool {
        self.days.is_empty() && self.apps.is_empty() && self.app_keys.is_empty() && self.shortcuts.is_empty()
    }

    /// Every date with anything counted.
    fn dates(&self) -> BTreeSet<String> {
        self.days.keys().chain(self.apps.keys()).chain(self.app_keys.keys()).chain(self.shortcuts.keys()).cloned().collect()
    }

    /// Puts the days in `newer` in place of the same ones here. Whole days: what a newer one lacks
    /// was cleared.
    fn replace(&mut self, newer: DaysSaved) {
        for date in newer.dates() {
            self.days.remove(&date);
            self.apps.remove(&date);
            self.app_keys.remove(&date);
            self.shortcuts.remove(&date);
        }
        self.days.extend(newer.days);
        self.apps.extend(newer.apps);
        self.app_keys.extend(newer.app_keys);
        self.shortcuts.extend(newer.shortcuts);
    }
}

/// Every day's counts, owned by the sync thread.
pub struct DayLog {
    /// Every day but `today`. Shared with the window, so the list is only copied when it changes,
    /// which is about once a day. The days in it stay shared even then.
    past: Arc<BTreeMap<Day, PastTally>>,
    today: Day,
    current: Tally,
    /// Keys per app on every day but `today`, shared like `past`.
    apps_past: Arc<BTreeMap<Day, PastCounts>>,
    /// Keys per app today.
    apps_current: AppCounts,
    /// Which keys were pressed in each app on every day but `today`, shared like `past`.
    app_keys_past: Arc<BTreeMap<Day, PastAppKeys>>,
    /// Which keys were pressed in each app today.
    app_keys_current: AppKeys,
    /// Shortcuts pressed on every day but `today`, shared like `past`.
    shortcuts_past: Arc<BTreeMap<Day, PastCounts>>,
    /// Shortcuts pressed today.
    shortcuts_current: ShortcutCounts,
    /// How much of the pending counters has already been credited. The counters only grow
    /// until a batch is sealed, which resets them and this.
    mark: Tally,
    /// Days that changed since `days.json` was last written, besides `today`, which always may have.
    unfiled: BTreeSet<Day>,
    /// Something was forgotten that `days.json` may still hold.
    forgot: bool,
}

impl DayLog {
    /// `filed` is what's in `days.json`, and `unfiled` the days in `state.json` ([`Self::unfiled`]).
    /// The rest is as for [`Self::new`].
    pub fn load(mut filed: DaysSaved, unfiled: DaysSaved, pending: Tally, today: Day) -> Self {
        let days = unfiled.dates().iter().filter_map(|date| parse(date)).filter(|&day| day != today).collect();
        filed.replace(unfiled);
        Self { unfiled: days, ..Self::new(filed, pending, today) }
    }

    /// `pending` is what the counters were restored with: it was credited before it was saved.
    /// Password managers counted by versions up to 0.1.7 are dropped, and gone from the files at
    /// the next save.
    pub fn new(mut saved: DaysSaved, pending: Tally, today: Day) -> Self {
        let forgot = forget_private_apps(&mut saved);
        let mut past = by_day(saved.days);
        let current = past.remove(&today).unwrap_or_default().open();
        let mut apps_past = by_day(saved.apps);
        let apps_current = apps_past.remove(&today).unwrap_or_default().open();
        let mut app_keys_past = by_day(saved.app_keys);
        let app_keys_current = app_keys_past.remove(&today).unwrap_or_default().open();
        let mut shortcuts_past = by_day(saved.shortcuts);
        let shortcuts_current = shortcuts_past.remove(&today).unwrap_or_default().open();
        Self {
            past: Arc::new(past),
            today,
            current,
            apps_past: Arc::new(apps_past),
            apps_current,
            app_keys_past: Arc::new(app_keys_past),
            app_keys_current,
            shortcuts_past: Arc::new(shortcuts_past),
            shortcuts_current,
            mark: pending,
            unfiled: BTreeSet::new(),
            forgot,
        }
    }

    /// Credits what the counters gained since the last call to `today`. `pending` is the
    /// counters' current reading.
    pub fn credit(&mut self, pending: &Tally, today: Day) {
        let gained = pending.since(&self.mark);
        self.mark = pending.clone();
        self.add(&gained, today);
    }

    /// The counters were drained into a batch: credits what they gained before that, and starts
    /// over from zero.
    pub fn sealed(&mut self, drained: &Tally, today: Day) {
        self.credit(drained, today);
        self.mark = Tally::default();
    }

    /// Credits keys pressed in each app to `today`: how many (`apps`), and which (`keys`).
    pub fn credit_apps(&mut self, apps: &AppCounts, keys: &AppKeys, today: Day) {
        self.roll(today);
        for (app, &n) in apps.iter().filter(|(_, n)| **n > 0) {
            *self.apps_current.entry(app.clone()).or_default() += n;
        }
        add_app_keys(&mut self.app_keys_current, keys);
    }

    /// Credits shortcuts pressed to `today`.
    pub fn credit_shortcuts(&mut self, counts: &ShortcutCounts, today: Day) {
        self.roll(today);
        for (shortcut, &n) in counts.iter().filter(|(_, n)| **n > 0) {
            *self.shortcuts_current.entry(shortcut.clone()).or_default() += n;
        }
    }

    fn add(&mut self, gained: &Tally, today: Day) {
        self.roll(today);
        if !nothing(gained) {
            self.current.add(gained);
        }
    }

    /// Files the current day away when `today` is a different one.
    pub fn roll(&mut self, today: Day) {
        if today == self.today {
            return;
        }
        // `self.today` is never among the past days, so nothing there is replaced.
        let done = std::mem::take(&mut self.current);
        let past = Arc::make_mut(&mut self.past);
        if !nothing(&done) {
            past.insert(self.today, (&done).into());
        }
        // A clock set back lands on a day already counted: carry on from it.
        self.current = past.remove(&today).unwrap_or_default().open();
        roll(&mut self.apps_past, &mut self.apps_current, self.today, today);
        roll(&mut self.app_keys_past, &mut self.app_keys_current, self.today, today);
        roll(&mut self.shortcuts_past, &mut self.shortcuts_current, self.today, today);
        self.unfiled.insert(self.today);
        self.today = today;
    }

    /// Forgets every day's counts (resetting the lifetime totals). Call after sealing, so the
    /// counters start from zero too. The keys per app and the shortcuts are kept;
    /// [`DayLog::clear_apps`] and [`DayLog::clear_shortcuts`] forget them.
    pub fn clear(&mut self) {
        self.past = Arc::default();
        self.current = Tally::default();
        self.forgot = true;
    }

    /// Forgets every day's keys per app, and which keys they were.
    pub fn clear_apps(&mut self) {
        self.apps_past = Arc::default();
        self.apps_current = AppCounts::default();
        self.app_keys_past = Arc::default();
        self.app_keys_current = AppKeys::default();
        self.forgot = true;
    }

    /// Forgets `app` on every day: how many keys were pressed in it, and which.
    pub fn forget_app(&mut self, app: &str) {
        let counts = forget_app(&mut self.apps_past, &mut self.apps_current, app);
        let keys = forget_app(&mut self.app_keys_past, &mut self.app_keys_current, app);
        self.forgot |= counts || keys;
    }

    /// Forgets every day's shortcuts.
    pub fn clear_shortcuts(&mut self) {
        self.shortcuts_past = Arc::default();
        self.shortcuts_current = ShortcutCounts::default();
        self.forgot = true;
    }

    /// Whether something was forgotten since `days.json` was last written, so it has to go from
    /// there and `state.json` at once.
    pub fn has_forgotten(&self) -> bool {
        self.forgot
    }

    /// Whether `days.json` has to be written. Not for today's counts, which `state.json` holds.
    pub fn needs_filing(&self) -> bool {
        self.forgot || !self.unfiled.is_empty()
    }

    /// Has today's counts so far written to `days.json` as well, at the next save.
    pub fn file_today(&mut self) {
        self.unfiled.insert(self.today);
    }

    /// `days.json` was written with [`Self::to_saved`].
    pub fn filed(&mut self) {
        self.unfiled.clear();
        self.forgot = false;
    }

    /// The days `days.json` doesn't have as they are now, for `state.json`: today, any day that
    /// ended since it was last written, and one the clock was set back from.
    pub fn unfiled(&self) -> DaysSaved {
        self.saved_days(|day| self.unfiled.contains(&day))
    }

    /// Every day, for `days.json` and backups.
    pub fn to_saved(&self) -> DaysSaved {
        self.saved_days(|_| true)
    }

    /// Today, and the past days to `keep`.
    fn saved_days(&self, keep: impl Fn(Day) -> bool) -> DaysSaved {
        let current = (!nothing(&self.current)).then(|| (&self.current).into());
        let days = by_date(&self.past, &keep, self.today, current);
        let apps = by_date(&self.apps_past, &keep, self.today, pack(&self.apps_current));
        let app_keys = by_date(&self.app_keys_past, &keep, self.today, pack(&self.app_keys_current));
        let shortcuts = by_date(&self.shortcuts_past, &keep, self.today, pack(&self.shortcuts_current));
        DaysSaved { days, apps, app_keys, shortcuts }
    }

    /// What the window needs; `lifetime` is every count ever, pending ones included.
    pub fn view(&self, lifetime: Tally) -> DaysView {
        DaysView {
            past: self.past.clone(),
            today: self.today,
            current: self.current.clone(),
            lifetime,
            apps_past: self.apps_past.clone(),
            apps_current: self.apps_current.clone(),
            app_keys_past: self.app_keys_past.clone(),
            app_keys_current: self.app_keys_current.clone(),
            shortcuts_past: self.shortcuts_past.clone(),
            shortcuts_current: self.shortcuts_current.clone(),
        }
    }
}

/// Days by their date in a file as days. Ones that aren't a date are left out.
fn by_day<T>(saved: BTreeMap<String, T>) -> BTreeMap<Day, T> {
    saved.into_iter().filter_map(|(date, counts)| Some((parse(&date)?, counts))).collect()
}

/// The past days to `keep`, and today if it has counts, by their date in a file.
fn by_date<T: Clone>(past: &BTreeMap<Day, T>, keep: impl Fn(Day) -> bool, today: Day, current: Option<T>) -> BTreeMap<String, T> {
    past.iter().filter(|(day, _)| keep(**day)).map(|(&day, counts)| (format(day), counts.clone())).chain(current.map(|counts| (format(today), counts))).collect()
}

/// Counts packed, if there are any.
fn pack<V: Value>(counts: &BTreeMap<String, V::Open>) -> Option<Packed<V>> {
    (!counts.is_empty()).then(|| counts.into())
}

/// Files `current`, the counts of the day `from`, with the past days, and takes up those of `to`.
fn roll<V: Value>(past: &mut Arc<BTreeMap<Day, Packed<V>>>, current: &mut BTreeMap<String, V::Open>, from: Day, to: Day) {
    let past = Arc::make_mut(past);
    if let Some(done) = pack(current) {
        past.insert(from, done);
    }
    *current = past.remove(&to).unwrap_or_default().open();
}

/// Drops password managers from the keys per app, and days left with no app; `true` if there
/// were any.
fn forget_private_apps(saved: &mut DaysSaved) -> bool {
    let mut found = false;
    let mut keep = |app: &str| {
        let private = input::is_private_app(app);
        found |= private;
        !private
    };
    saved.apps.values_mut().for_each(|day| day.retain(&mut keep));
    saved.app_keys.values_mut().for_each(|day| day.retain(&mut keep));
    saved.apps.retain(|_, day| !day.is_empty());
    saved.app_keys.retain(|_, day| !day.is_empty());
    found
}

/// Drops `app` from what's kept per app on every day, and days left with no app; `true` if it was
/// there.
fn forget_app<V: Value>(past: &mut Arc<BTreeMap<Day, Packed<V>>>, current: &mut BTreeMap<String, V::Open>, app: &str) -> bool {
    let mut found = current.remove(app).is_some();
    if past.values().any(|day| day.get(app).is_some()) {
        found = true;
        Arc::make_mut(past).retain(|_, day| {
            day.retain(|name| name != app);
            !day.is_empty()
        });
    }
    found
}

/// Apps (or shortcuts) counted at all, busiest first; ties go alphabetically.
pub fn busiest(counts: BTreeMap<String, u64>) -> Vec<(String, u64)> {
    let mut counts: Vec<(String, u64)> = counts.into_iter().filter(|(_, n)| *n > 0).collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

/// Adds up the counts of each name.
fn add_up<'a>(counts: impl Iterator<Item = (&'a str, u64)>) -> BTreeMap<String, u64> {
    let mut sum = BTreeMap::<String, u64>::new();
    for (name, n) in counts {
        match sum.get_mut(name) {
            Some(so_far) => *so_far += n,
            None => _ = sum.insert(name.to_owned(), n),
        }
    }
    sum
}

/// Today's counts as the past days' are read, or none if it isn't in the span.
fn entries(counts: Option<&BTreeMap<String, u64>>) -> impl Iterator<Item = (&str, u64)> {
    counts.into_iter().flatten().map(|(name, &n)| (name.as_str(), n))
}

/// Adds `more` into `into`, skipping zeros.
fn add_app_keys(into: &mut AppKeys, more: &AppKeys) {
    for (app, keys) in more {
        for (code, &n) in keys.iter().filter(|(_, n)| **n > 0) {
            *into.entry(app.clone()).or_default().entry(code.clone()).or_default() += n;
        }
    }
}

/// Whether `t` counted nothing. A reading can catch a key's press before the total's, so the
/// keys are checked too, or that press would be dropped.
fn nothing(t: &Tally) -> bool {
    t.is_empty() && t.keys.is_empty()
}

/// Every day's counts as the window sees them.
#[derive(Clone, Debug, Default)]
pub struct DaysView {
    pub past: Arc<BTreeMap<Day, PastTally>>,
    pub today: Day,
    /// Today's counts so far.
    pub current: Tally,
    pub lifetime: Tally,
    /// Keys per app on every day but today, and today so far.
    pub apps_past: Arc<BTreeMap<Day, PastCounts>>,
    pub apps_current: AppCounts,
    /// Which keys were pressed in each app on every day but today, and today so far.
    pub app_keys_past: Arc<BTreeMap<Day, PastAppKeys>>,
    pub app_keys_current: AppKeys,
    /// Shortcuts pressed on every day but today, and today so far.
    pub shortcuts_past: Arc<BTreeMap<Day, PastCounts>>,
    pub shortcuts_current: ShortcutCounts,
}

impl PartialEq for DaysView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.past, &other.past)
            && self.today == other.today
            && self.current == other.current
            && self.lifetime == other.lifetime
            && Arc::ptr_eq(&self.apps_past, &other.apps_past)
            && self.apps_current == other.apps_current
            && Arc::ptr_eq(&self.app_keys_past, &other.app_keys_past)
            && self.app_keys_current == other.app_keys_current
            && Arc::ptr_eq(&self.shortcuts_past, &other.shortcuts_past)
            && self.shortcuts_current == other.shortcuts_current
    }
}

impl DaysView {
    /// Whether `other` differs from this in pointer travel at most.
    pub fn same_but_travel(&self, other: &Self) -> bool {
        let mut other = other.clone();
        other.current.mouse.distance_px = self.current.mouse.distance_px;
        other.lifetime.mouse.distance_px = self.lifetime.mouse.distance_px;
        *self == other
    }

    /// Everything counted in `span` (first and last day), or ever with `None`.
    pub fn tally(&self, span: Option<(Day, Day)>) -> Tally {
        let Some((first, last)) = span else { return self.lifetime.clone() };
        let past = || self.past.range(first..=last).map(|(_, t)| t);
        let mut sum = Tally { keys: add_up(past().flat_map(|t| t.keys.iter())), ..Tally::default() };
        for tally in past() {
            sum.keys_total += tally.keys_total;
            sum.mouse.add(&tally.mouse);
        }
        if (first..=last).contains(&self.today) {
            sum.add(&self.current);
        }
        sum
    }

    /// Keys pressed per app in `span` (first and last day), or on every day kept with `None`,
    /// busiest first; ties go alphabetically.
    pub fn apps(&self, span: Option<(Day, Day)>) -> Vec<(String, u64)> {
        let (first, last) = span.unwrap_or((Day::MIN, Day::MAX));
        let today = (first..=last).contains(&self.today).then_some(&self.apps_current);
        busiest(add_up(self.apps_past.range(first..=last).flat_map(|(_, day)| day.iter()).chain(entries(today))))
    }

    /// How many of `app`'s keys are kept, over every day; `None` when nothing is.
    pub fn kept(&self, app: &str) -> Option<u64> {
        let counts = self.apps_past.values().filter_map(|day| day.get(app)).chain(self.apps_current.get(app).copied()).sum::<u64>();
        // Counted together, but either could be missing from an edited file.
        Some(counts.max(self.app_tally(app, None).keys_total)).filter(|&n| n > 0)
    }

    /// Whether [`DaysView::kept`] finds anything, without adding it up: stops at the newest day that
    /// has some.
    pub fn has_kept(&self, app: &str) -> bool {
        self.apps_current.get(app).is_some_and(|&n| n > 0)
            || self.apps_past.values().rev().any(|day| day.get(app).is_some_and(|n| n > 0))
            || self.app_keys_current.get(app).is_some_and(|keys| keys.values().any(|&n| n > 0))
            || self.app_keys_past.values().rev().any(|day| day.get(app).is_some_and(|mut keys| keys.any(|(_, n)| n > 0)))
    }

    /// Drops `app` from this copy; [`DayLog::forget_app`] forgets it for good.
    pub fn forget_app(&mut self, app: &str) {
        forget_app(&mut self.apps_past, &mut self.apps_current, app);
        forget_app(&mut self.app_keys_past, &mut self.app_keys_current, app);
    }

    /// Whether any app's keys were ever kept.
    pub fn has_apps(&self) -> bool {
        !self.apps_current.is_empty() || !self.apps_past.is_empty()
    }

    /// Which keys were pressed in `app` in `span` (first and last day), or on every day kept
    /// with `None`. Only keys the keyboard draws, and only since they began to be kept.
    pub fn app_tally(&self, app: &str, span: Option<(Day, Day)>) -> Tally {
        let (first, last) = span.unwrap_or((Day::MIN, Day::MAX));
        let today = (first..=last).contains(&self.today).then(|| self.app_keys_current.get(app)).flatten();
        let keys = add_up(self.app_keys_past.range(first..=last).filter_map(|(_, day)| day.get(app)).flatten().chain(entries(today)));
        Tally { keys_total: keys.values().sum(), keys, ..Tally::default() }
    }

    /// The apps with keys kept in `span` (as [`DaysView::app_tally`]), busiest first; ties go
    /// alphabetically.
    pub fn apps_with_keys(&self, span: Option<(Day, Day)>) -> Vec<(String, u64)> {
        let (first, last) = span.unwrap_or((Day::MIN, Day::MAX));
        let today = (first..=last).contains(&self.today).then_some(&self.app_keys_current);
        let past = self.app_keys_past.range(first..=last).flat_map(|(_, day)| day.iter()).map(|(app, keys)| (app, keys.total()));
        busiest(add_up(past.chain(today.into_iter().flatten().map(|(app, keys)| (app.as_str(), keys.values().sum())))))
    }

    /// Whether which keys were pressed in any app was ever kept.
    pub fn has_app_keys(&self) -> bool {
        !self.app_keys_current.is_empty() || !self.app_keys_past.is_empty()
    }

    /// Shortcuts pressed in `span` (first and last day), or on every day kept with `None`, most
    /// pressed first; ties go alphabetically.
    pub fn shortcuts(&self, span: Option<(Day, Day)>) -> Vec<(String, u64)> {
        let (first, last) = span.unwrap_or((Day::MIN, Day::MAX));
        let today = (first..=last).contains(&self.today).then_some(&self.shortcuts_current);
        busiest(add_up(self.shortcuts_past.range(first..=last).flat_map(|(_, day)| day.iter()).chain(entries(today))))
    }

    /// Whether any shortcuts were ever kept.
    pub fn has_shortcuts(&self) -> bool {
        !self.shortcuts_current.is_empty() || !self.shortcuts_past.is_empty()
    }

    /// Made-up days of typing, for headless renders (`--scene lit`).
    pub fn demo(today: Day) -> Self {
        use crate::keyboard::KEYS;
        // Rough English letter and key frequencies, per 10,000 presses.
        let weights: &[(&str, u64)] = &[
            ("Space", 1500), ("KeyE", 900), ("KeyT", 650), ("KeyA", 580), ("KeyO", 560), ("KeyI", 520), ("KeyN", 500),
            ("KeyS", 470), ("KeyR", 450), ("KeyH", 380), ("KeyL", 300), ("KeyD", 280), ("Backspace", 420), ("KeyC", 210),
            ("KeyU", 200), ("KeyM", 180), ("KeyF", 160), ("KeyP", 150), ("KeyG", 140), ("KeyW", 140), ("KeyY", 130),
            ("KeyB", 100), ("Comma", 110), ("Period", 120), ("KeyV", 70), ("KeyK", 50), ("ShiftLeft", 260), ("Enter", 180),
            ("ControlLeft", 160), ("KeyX", 20), ("KeyJ", 15), ("KeyQ", 10), ("KeyZ", 8), ("Tab", 60), ("ArrowDown", 70),
            ("ArrowUp", 60), ("ArrowLeft", 40), ("ArrowRight", 45), ("Slash", 25), ("Semicolon", 20), ("Quote", 30),
            ("Digit1", 20), ("Digit2", 18), ("Digit0", 16), ("MetaLeft", 12), ("AltLeft", 25), ("Escape", 30), ("Minus", 15),
        ];
        let day_tally = |scale: u64| {
            let mut tally = Tally::default();
            for &(code, w) in weights {
                debug_assert!(KEYS.iter().any(|k| k.code == code), "{code}");
                tally.keys.insert(code.to_owned(), w * scale / 10);
                tally.keys_total += w * scale / 10;
            }
            tally.mouse.left = 90 * scale;
            tally.mouse.right = 9 * scale;
            tally.mouse.middle = scale;
            tally.mouse.back = scale / 2;
            tally.mouse.wheel = 140 * scale;
            tally.mouse.distance_px = 400_000 * scale;
            tally
        };
        // A little over a year for the Trends page, with days off so streaks end.
        let past: BTreeMap<Day, PastTally> =
            (1..400).filter(|ago| *ago != 12 && ago % 31 != 0).map(|ago| (today - ago, (&day_tally(3 + (ago as u64 * 7) % 11)).into())).collect();
        let mut lifetime = day_tally(600);
        past.values().for_each(|t| lifetime.add(&t.open()));
        let app_weights: &[(&str, u64)] = &[
            ("code.exe", 520), ("discord.exe", 260), ("firefox.exe", 140), ("windowsterminal.exe", 90), ("slack.exe", 60),
            ("obsidian.exe", 34), ("winword.exe", 18), ("notepad.exe", 9), ("explorer.exe", 5), ("keypulse.exe", 3),
            ("chrome.exe", 2), ("javaw.exe", 1),
        ];
        let day_apps = |scale: u64| -> AppCounts { app_weights.iter().map(|&(app, w)| (app.to_owned(), w * scale)).collect() };
        let apps_past = (1..40).map(|ago| (today - ago, (&day_apps(3 + (ago as u64 * 7) % 11)).into())).collect();
        // Each app leans on its own keys: an editor on arrows and Enter, a chat app on Space.
        let lean: &[(&str, &[&str])] = &[
            ("code.exe", &["ArrowDown", "ArrowUp", "Enter", "Tab", "ControlLeft", "Semicolon", "Slash"]),
            ("discord.exe", &["Space", "Enter", "Backspace", "Period"]),
            ("firefox.exe", &["ControlLeft", "KeyT", "KeyW", "Tab"]),
            ("windowsterminal.exe", &["ArrowUp", "Enter", "Tab", "Minus"]),
        ];
        let day_app_keys = |scale: u64| -> AppKeys {
            lean.iter()
                .map(|&(app, favourites)| {
                    let keys = weights.iter().map(|&(code, w)| (code.to_owned(), w * scale * if favourites.contains(&code) { 6 } else { 1 } / 20)).collect();
                    (app.to_owned(), keys)
                })
                .collect()
        };
        let app_keys_past = (1..40).map(|ago| (today - ago, (&day_app_keys(3 + (ago as u64 * 7) % 11)).into())).collect();
        let shortcut_weights: &[(&str, u64)] = &[
            ("Ctrl+KeyC", 96), ("Ctrl+KeyV", 88), ("Alt+Tab", 71), ("Ctrl+KeyS", 52), ("Ctrl+KeyZ", 37), ("Ctrl+Backspace", 29),
            ("Ctrl+KeyT", 21), ("Ctrl+KeyW", 19), ("Ctrl+KeyF", 16), ("Win+Shift+KeyS", 13), ("Ctrl+KeyA", 12), ("Ctrl+Shift+KeyP", 11),
            ("Ctrl+KeyX", 9), ("Ctrl+ArrowRight", 8), ("Win+KeyE", 7), ("Ctrl+Shift+KeyT", 6), ("Ctrl+Slash", 5), ("Alt+F4", 4),
            ("Win+Ctrl+Alt+Shift+PageDown", 3), ("Ctrl+Shift+Escape", 2), ("Ctrl+Numpad0", 1), ("Win+KeyL", 1), ("Ctrl+Space", 1),
        ];
        let day_shortcuts = |scale: u64| -> ShortcutCounts { shortcut_weights.iter().map(|&(id, w)| (id.to_owned(), w * scale / 3)).collect() };
        let shortcuts_past = (1..40).map(|ago| (today - ago, (&day_shortcuts(3 + (ago as u64 * 7) % 11)).into())).collect();
        Self {
            past: Arc::new(past),
            today,
            current: day_tally(4),
            lifetime,
            apps_past: Arc::new(apps_past),
            apps_current: day_apps(4),
            app_keys_past: Arc::new(app_keys_past),
            app_keys_current: day_app_keys(4),
            shortcuts_past: Arc::new(shortcuts_past),
            shortcuts_current: day_shortcuts(4),
        }
    }
}

/// Today, in local time.
pub fn today() -> Day {
    let (y, m, d) = local_date();
    from_civil(y, m, d)
}

#[allow(unsafe_code)]
fn local_date() -> (i64, u32, u32) {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = SYSTEMTIME::default();
    // SAFETY: GetLocalTime only fills in the SYSTEMTIME it's given, which lives on this stack.
    unsafe { GetLocalTime(&mut t) };
    (t.wYear as i64, t.wMonth as u32, t.wDay as u32)
}

/// The day of a calendar date (Howard Hinnant's `days_from_civil`).
pub fn from_civil(y: i64, m: u32, d: u32) -> Day {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The calendar date of a day: year, month (1–12) and day of the month.
pub fn civil(day: Day) -> (i64, u32, u32) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `2026-12-18`.
pub fn format(day: Day) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Reads `2026-12-18` (or `2026-12-8`); `None` unless it's a real date.
pub fn parse(s: &str) -> Option<Day> {
    let mut parts = s.trim().splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let day = from_civil(y, m, d);
    (civil(day) == (y, m, d)).then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(code: &str, n: u64) -> Tally {
        let mut t = Tally { keys_total: n, ..Tally::default() };
        t.keys.insert(code.into(), n);
        t
    }

    #[test]
    fn travel_alone_is_told_apart() {
        let view = DaysView { current: keys("KeyA", 1), lifetime: keys("KeyA", 5), ..DaysView::default() };
        let mut moved = view.clone();
        moved.current.mouse.distance_px += 100;
        moved.lifetime.mouse.distance_px += 100;
        assert!(view != moved && view.same_but_travel(&moved));
        moved.current.mouse.left += 1;
        assert!(!view.same_but_travel(&moved));
    }

    #[test]
    fn calendar_round_trips() {
        assert_eq!(from_civil(1970, 1, 1), 0);
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(format(from_civil(2026, 12, 18)), "2026-12-18");
        assert_eq!(civil(from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(from_civil(2025, 3, 1) - from_civil(2025, 2, 28), 1);
        assert_eq!(from_civil(2024, 3, 1) - from_civil(2024, 2, 28), 2);
        for day in -1000..30_000 {
            let (y, m, d) = civil(day);
            assert_eq!(from_civil(y, m, d), day);
        }
        assert_eq!(parse(" 2026-12-8 "), Some(from_civil(2026, 12, 8)));
        assert_eq!(parse("2025-02-29"), None, "not a leap year");
        assert_eq!(parse("2026-13-01"), None);
        assert_eq!(parse("yesterday"), None);
    }

    #[test]
    fn ranges_cover_the_right_days() {
        let today = 100;
        assert_eq!(Range::Today.span(today, (0, 0)), Some((100, 100)));
        assert_eq!(Range::Yesterday.span(today, (0, 0)), Some((99, 99)));
        assert_eq!(Range::Week.span(today, (0, 0)), Some((94, 100)));
        assert_eq!(Range::Month.span(today, (0, 0)), Some((71, 100)));
        assert_eq!(Range::AllTime.span(today, (0, 0)), None);
        assert_eq!(Range::Custom.span(today, (90, 80)), Some((80, 90)), "backwards spans are flipped");
    }

    #[test]
    fn counts_land_on_the_day_they_happened() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit(&keys("KeyA", 3), 10);
        log.credit(&keys("KeyA", 5), 10); // the counters kept growing: 2 more
        assert_eq!(log.view(Tally::default()).current.keys["KeyA"], 5);

        // Midnight: what comes next goes to the new day.
        log.credit(&keys("KeyA", 9), 11);
        let view = log.view(keys("KeyA", 1000));
        assert_eq!(view.past[&10].keys.get("KeyA").unwrap(), 5);
        assert_eq!(view.current.keys["KeyA"], 4);
        assert_eq!(view.tally(Range::Week.span(11, (0, 0))).keys["KeyA"], 9);
        assert_eq!(view.tally(Range::Yesterday.span(11, (0, 0))).keys["KeyA"], 5);
        assert_eq!(view.tally(None).keys["KeyA"], 1000, "all time is the lifetime total");

        // Sealing drains the counters, so the next reading starts from zero.
        log.sealed(&keys("KeyA", 10), 11);
        log.credit(&keys("KeyA", 2), 11);
        assert_eq!(log.view(Tally::default()).current.keys["KeyA"], 7);

        log.clear();
        let view = log.view(Tally::default());
        assert!(view.past.is_empty() && view.current.is_empty());
        assert!(log.to_saved().days.is_empty());
    }

    #[test]
    fn saved_days_round_trip_and_restored_counts_are_not_counted_twice() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit(&keys("KeyA", 3), 10);
        log.credit(&keys("KeyA", 4), 11);
        let saved = log.to_saved();
        assert_eq!(saved.days.keys().collect::<Vec<_>>(), ["1970-01-11", "1970-01-12"]);

        // After a restart the counters hold the 4 saved as pending; only new presses count.
        let json = serde_json::to_string(&saved).unwrap();
        let mut log = DayLog::new(serde_json::from_str(&json).unwrap(), keys("KeyA", 4), 11);
        log.credit(&keys("KeyA", 6), 11);
        let view = log.view(Tally::default());
        assert_eq!(view.current.keys["KeyA"], 3);
        assert_eq!(view.past[&10].keys.get("KeyA").unwrap(), 3);

        // A reading that caught a key's press but not yet the total's still counts the key.
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 0);
        let mut torn = keys("KeyA", 1);
        torn.keys_total = 0;
        log.credit(&torn, 0);
        assert_eq!(log.view(Tally::default()).current.keys["KeyA"], 1);

        let junk = DaysSaved { days: [("not a day".to_owned(), (&keys("KeyA", 1)).into())].into(), ..DaysSaved::default() };
        assert!(DayLog::new(junk, Tally::default(), 0).view(Tally::default()).past.is_empty());
    }

    fn apps(list: &[(&str, u64)]) -> AppCounts {
        list.iter().map(|&(app, n)| (app.to_owned(), n)).collect()
    }

    #[test]
    fn keys_per_app_land_on_their_day_and_add_up_over_a_range() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit_apps(&apps(&[("code.exe", 5), ("firefox.exe", 2)]), &AppKeys::new(), 10);
        log.credit_apps(&apps(&[("code.exe", 1), ("idle.exe", 0)]), &AppKeys::new(), 10);
        // Midnight, by way of the keyboard counts: today's apps are filed under yesterday.
        log.credit(&keys("KeyA", 1), 11);
        log.credit_apps(&apps(&[("firefox.exe", 7)]), &AppKeys::new(), 11);

        let view = log.view(Tally::default());
        assert!(view.has_apps());
        assert_eq!(view.apps(Some((10, 10))), [("code.exe".to_owned(), 6), ("firefox.exe".to_owned(), 2)]);
        assert_eq!(view.apps(Some((11, 11))), [("firefox.exe".to_owned(), 7)]);
        assert_eq!(view.apps(Range::Week.span(11, (0, 0))), [("firefox.exe".to_owned(), 9), ("code.exe".to_owned(), 6)]);
        assert_eq!(view.apps(None), view.apps(Range::Week.span(11, (0, 0))), "all time is every day kept");
        assert!(view.apps(Some((1, 5))).is_empty());

        // Saved and restored as they were.
        let json = serde_json::to_string(&log.to_saved()).unwrap();
        let restored = DayLog::new(serde_json::from_str(&json).unwrap(), Tally::default(), 11).view(Tally::default());
        assert_eq!(restored.apps(None), view.apps(None));
        assert_eq!(restored.apps_current, apps(&[("firefox.exe", 7)]));

        // Resetting the totals keeps them; clearing them keeps the keyboard's days.
        log.clear();
        assert!(log.view(Tally::default()).has_apps());
        log.credit(&keys("KeyA", 4), 11);
        log.clear_apps();
        let view = log.view(Tally::default());
        assert!(!view.has_apps() && view.apps(None).is_empty());
        assert_eq!(view.current.keys["KeyA"], 3);
        assert!(log.to_saved().apps.is_empty());
        assert!(!serde_json::to_string(&log.to_saved()).unwrap().contains("apps"), "no apps field when none are kept");
    }

    fn app_keys(list: &[(&str, &str, u64)]) -> AppKeys {
        let mut keys = AppKeys::new();
        for &(app, code, n) in list {
            keys.entry(app.to_owned()).or_default().insert(code.to_owned(), n);
        }
        keys
    }

    #[test]
    fn which_keys_each_app_pressed_land_on_their_day() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit_apps(&apps(&[("code.exe", 3)]), &app_keys(&[("code.exe", "KeyA", 2), ("code.exe", "Enter", 1)]), 10);
        log.credit_apps(&AppCounts::new(), &app_keys(&[("code.exe", "KeyA", 1), ("idle.exe", "KeyB", 0)]), 10);
        // Midnight: today's keys are filed under yesterday.
        log.credit_apps(&AppCounts::new(), &app_keys(&[("code.exe", "KeyA", 4), ("firefox.exe", "Tab", 9)]), 11);

        let view = log.view(Tally::default());
        assert!(view.has_app_keys());
        let day10 = view.app_tally("code.exe", Some((10, 10)));
        assert_eq!((day10.keys["KeyA"], day10.keys["Enter"], day10.keys_total), (3, 1, 4));
        let week = view.app_tally("code.exe", Range::Week.span(11, (0, 0)));
        assert_eq!((week.keys["KeyA"], week.keys_total), (7, 8));
        assert_eq!(view.app_tally("code.exe", None), week, "all time is every day kept");
        assert!(view.app_tally("idle.exe", None).keys.is_empty(), "no zero entries");
        assert!(view.app_tally("code.exe", Some((1, 5))).keys.is_empty());
        assert_eq!(view.apps_with_keys(Some((11, 11))), [("firefox.exe".to_owned(), 9), ("code.exe".to_owned(), 4)]);
        assert_eq!(view.apps_with_keys(Some((10, 10))), [("code.exe".to_owned(), 4)]);

        // Saved and restored as they were.
        let json = serde_json::to_string(&log.to_saved()).unwrap();
        let restored = DayLog::new(serde_json::from_str(&json).unwrap(), Tally::default(), 11).view(Tally::default());
        assert_eq!(restored.app_tally("code.exe", None), week);
        assert_eq!(restored.app_keys_current, app_keys(&[("code.exe", "KeyA", 4), ("firefox.exe", "Tab", 9)]));

        // Resetting the totals keeps them; clearing app history forgets them too.
        log.clear();
        assert!(log.view(Tally::default()).has_app_keys());
        log.clear_apps();
        assert!(!log.view(Tally::default()).has_app_keys());
        assert!(!serde_json::to_string(&log.to_saved()).unwrap().contains("app_keys"), "no app_keys field when none are kept");
    }

    #[test]
    fn one_app_can_be_forgotten_on_every_day() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit(&keys("KeyA", 9), 10);
        log.credit_apps(&apps(&[("game.exe", 3)]), &app_keys(&[("game.exe", "KeyW", 3)]), 10);
        log.credit_apps(&apps(&[("game.exe", 4), ("code.exe", 2)]), &app_keys(&[("game.exe", "KeyW", 4), ("code.exe", "KeyA", 2)]), 11);
        let mut shown = log.view(Tally::default());
        assert_eq!((shown.kept("game.exe"), shown.kept("other.exe")), (Some(7), None));
        log.filed();
        log.forget_app("other.exe");
        assert!(!log.needs_filing(), "nothing was kept for it");

        log.forget_app("game.exe");
        assert!(log.has_forgotten());
        let json = serde_json::to_string(&log.to_saved()).unwrap();
        assert!(!json.contains("game.exe") && json.contains("code.exe"), "{json}");
        let view = log.view(Tally::default());
        assert_eq!(view.kept("game.exe"), None);
        assert!(view.apps_past.is_empty(), "a day with no other app goes too");
        assert_eq!(view.past[&10].keys.get("KeyA").unwrap(), 9, "the keyboard's counts stay");

        assert_eq!(shown.kept("game.exe"), Some(7), "the window has its own copy");
        shown.forget_app("game.exe");
        assert_eq!((shown.kept("game.exe"), shown.kept("code.exe")), (None, Some(2)));
    }

    #[test]
    fn shortcuts_land_on_their_day_and_add_up_over_a_range() {
        let shortcuts = |list: &[(&str, u64)]| -> ShortcutCounts { list.iter().map(|&(id, n)| (id.to_owned(), n)).collect() };
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit_shortcuts(&shortcuts(&[("Ctrl+KeyC", 4), ("Alt+Tab", 2)]), 10);
        log.credit_shortcuts(&shortcuts(&[("Ctrl+KeyV", 0)]), 10);
        // Midnight, by way of the keyboard counts, then the clock set back a day and forward again.
        log.credit(&keys("KeyA", 1), 11);
        log.credit_shortcuts(&shortcuts(&[("Alt+Tab", 7)]), 11);
        log.credit_shortcuts(&shortcuts(&[("Ctrl+KeyC", 1)]), 10);
        log.credit_shortcuts(&shortcuts(&[("Alt+Tab", 1)]), 11);

        let view = log.view(Tally::default());
        assert!(view.has_shortcuts());
        let ranked = |list: &[(&str, u64)]| list.iter().map(|&(id, n)| (id.to_owned(), n)).collect::<Vec<_>>();
        assert_eq!(view.shortcuts(Some((10, 10))), ranked(&[("Ctrl+KeyC", 5), ("Alt+Tab", 2)]));
        assert_eq!(view.shortcuts(Some((11, 11))), ranked(&[("Alt+Tab", 8)]));
        assert_eq!(view.shortcuts(Range::Week.span(11, (0, 0))), ranked(&[("Alt+Tab", 10), ("Ctrl+KeyC", 5)]));
        assert_eq!(view.shortcuts(None), view.shortcuts(Some((10, 11))), "all time is every day kept");
        assert!(view.shortcuts(Some((1, 5))).is_empty());

        // Saved and restored as they were.
        let json = serde_json::to_string(&log.to_saved()).unwrap();
        let restored = DayLog::new(serde_json::from_str(&json).unwrap(), Tally::default(), 11).view(Tally::default());
        assert_eq!(restored.shortcuts(None), view.shortcuts(None));
        assert_eq!(restored.shortcuts_current, shortcuts(&[("Alt+Tab", 8)]));

        // Resetting the totals or clearing app history keeps them; clearing them keeps the rest.
        log.clear();
        log.clear_apps();
        assert!(log.view(Tally::default()).has_shortcuts());
        log.credit(&keys("KeyA", 4), 11);
        log.clear_shortcuts();
        let view = log.view(Tally::default());
        assert!(!view.has_shortcuts() && view.shortcuts(None).is_empty());
        assert_eq!(view.current.keys["KeyA"], 3);
        assert!(!serde_json::to_string(&log.to_saved()).unwrap().contains("shortcuts"), "no shortcuts field when none are kept");
    }

    #[test]
    fn password_managers_kept_by_older_versions_are_dropped() {
        let saved = DaysSaved {
            apps: [
                ("1970-01-11".to_owned(), (&apps(&[("1password.exe", 12), ("code.exe", 5)])).into()),
                ("1970-01-12".to_owned(), (&apps(&[("bitwarden.exe", 9)])).into()),
            ]
            .into(),
            app_keys: [("1970-01-11".to_owned(), (&app_keys(&[("1password.exe", "KeyH", 2), ("code.exe", "KeyA", 5)])).into())].into(),
            ..DaysSaved::default()
        };
        let log = DayLog::new(saved, Tally::default(), 11);
        assert!(log.has_forgotten(), "so the files are rewritten without them");
        assert_eq!(log.view(Tally::default()).apps(None), [("code.exe".to_owned(), 5)]);
        let json = serde_json::to_string(&log.to_saved()).unwrap();
        assert!(!json.contains("1password") && !json.contains("bitwarden"), "{json}");
        assert!(!DayLog::new(log.to_saved(), Tally::default(), 11).needs_filing(), "nothing left to drop");
    }

    #[test]
    fn days_wait_beside_the_totals_until_they_are_filed() {
        let on = |day: Day, n: u64| (format(day), n);
        let kept = |saved: &DaysSaved| saved.days.iter().map(|(day, t)| (day.clone(), t.keys_total)).collect::<Vec<_>>();
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit(&keys("KeyA", 3), 10);
        assert!(!log.needs_filing(), "today changes all the time, so it isn't filed yet");
        assert_eq!(kept(&log.unfiled()), [on(10, 3)]);

        // Midnight: yesterday waits until it's filed, however long that takes.
        log.credit(&keys("KeyA", 7), 11);
        log.credit(&keys("KeyA", 8), 12);
        assert!(log.needs_filing() && !log.has_forgotten());
        assert_eq!(kept(&log.unfiled()), [on(10, 3), on(11, 4), on(12, 1)]);
        let filed = log.to_saved();
        log.filed();
        assert!(!log.needs_filing());
        assert_eq!(kept(&log.unfiled()), [on(12, 1)]);

        // The clock is set back onto a day that's filed, which then changes, as does the one it left.
        log.credit(&keys("KeyA", 10), 12);
        log.credit(&keys("KeyA", 15), 10);
        assert!(log.needs_filing());
        assert_eq!(kept(&log.unfiled()), [on(10, 8), on(12, 3)]);

        // A restart puts those in place of the older ones, whichever day it is by then.
        for today in [10, 12, 20] {
            let back = DayLog::load(filed.clone(), log.unfiled(), keys("KeyA", 15), today);
            assert_eq!(kept(&back.to_saved()), [on(10, 8), on(11, 4), on(12, 3)]);
            assert!(back.needs_filing(), "one of them isn't today");
        }
        log.filed();
        let back = DayLog::load(filed, log.unfiled(), keys("KeyA", 15), 10);
        assert!(!back.needs_filing(), "only today is new");
    }

    #[test]
    fn a_day_cleared_since_it_was_filed_stays_cleared() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        log.credit(&keys("KeyA", 9), 10);
        log.credit_apps(&apps(&[("game.exe", 3)]), &app_keys(&[("game.exe", "KeyW", 3)]), 10);
        log.credit_shortcuts(&[("Ctrl+KeyC".to_owned(), 1)].into(), 10);
        let filed = log.to_saved();
        log.clear_apps();
        log.clear_shortcuts();
        // One field of the day is still there: the others aren't taken from the older copy.
        let back = DayLog::load(filed, log.unfiled(), Tally::default(), 10).view(Tally::default());
        assert_eq!(back.current.keys_total, 9);
        assert!(!back.has_apps() && !back.has_app_keys() && !back.has_shortcuts());
    }

    #[test]
    fn midnight_copies_no_past_day() {
        let mut log = DayLog::new(DaysSaved::default(), Tally::default(), 10);
        for day in 10..14 {
            log.credit(&keys("KeyA", day as u64), day);
            log.credit_apps(&apps(&[("code.exe", 3)]), &app_keys(&[("code.exe", "KeyA", 2)]), day);
            log.credit_shortcuts(&[("Ctrl+KeyC".to_owned(), 1)].into(), day);
        }
        let same = |a: &DaysView, b: &DaysView, day: Day| {
            [
                a.past[&day].keys.is_shared_with(&b.past[&day].keys),
                a.apps_past[&day].is_shared_with(&b.apps_past[&day]),
                a.app_keys_past[&day].is_shared_with(&b.app_keys_past[&day]),
                a.shortcuts_past[&day].is_shared_with(&b.shortcuts_past[&day]),
            ]
        };
        let shown = log.view(Tally::default());
        log.credit(&keys("KeyA", 14), 14);
        let view = log.view(Tally::default());
        assert!(shown != view && !shown.past.contains_key(&13) && view.past.contains_key(&13), "the window's list is its own");
        assert!((10..13).all(|day| same(&shown, &view, day) == [true; 4]));

        // The clock set back into a past day and forward again: that day changes and no other.
        log.credit(&keys("KeyA", 20), 11);
        log.credit(&keys("KeyA", 21), 14);
        let back = log.view(Tally::default());
        assert_eq!((back.past[&11].keys_total, shown.past[&11].keys_total), (7, 1));
        assert!(!same(&shown, &back, 11)[0] && same(&shown, &back, 10) == [true; 4] && same(&shown, &back, 12) == [true; 4]);

        // Saving copies none either.
        assert!(log.to_saved().apps[&format(10)].is_shared_with(&back.apps_past[&10]));
    }

    #[test]
    fn unknown_names_and_huge_counts_are_written_back_as_they_were() {
        let day = r#"{"keys_total":18446744073709551615,"keys":{"":1,"F99":4294967296,"KeyA":0,"Zoom":3},"mouse":{"left":1,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":9007199254740993}}"#;
        let app_keys = r#"{"a, \"b\".exe":{"F99":7,"KeyB":300},"nothing.exe":{},"прог.exe":{"KeyA":1}}"#;
        let json = [
            r#"{"days":{"1970-01-11":"#, day, r#","1970-01-12":"#, day,
            r#"},"apps":{"1970-01-11":{"KeyA":5,"x.exe":0}},"app_keys":{"1970-01-11":"#, app_keys,
            r#"},"shortcuts":{"1970-01-11":{"Ctrl+New Key":18446744073709551615}}}"#,
        ]
        .concat();
        let file: DaysSaved = serde_json::from_str(&json).unwrap();
        // Whether that day is over, is today, or was today again after the clock was set back.
        for today in [10, 11, 20] {
            let mut log = DayLog::new(file.clone(), Tally::default(), today);
            assert_eq!(serde_json::to_string(&log.to_saved()).unwrap(), json, "today is {today}");
            for next in [10, 30] {
                log.credit(&Tally::default(), next);
                assert_eq!(serde_json::to_string(&log.to_saved()).unwrap(), json, "from {today} to {next}");
            }
        }
    }

    /// Files with anything in them, whole or damaged, read as they do without packing.
    #[test]
    fn any_file_reads_as_it_would_unpacked() {
        type Below<'a> = &'a mut dyn FnMut(usize) -> usize;
        type Make<'a> = &'a mut dyn FnMut(Below) -> String;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let names = ["KeyA", "KeyB", "Space", "Other", "F99", "", "code.exe", "a \\\"b\\\", c.exe", "прог.exe", "\\u0041pp", "😀", "Ctrl+KeyC"];
        let (mut read, mut refused, mut out_of_order) = (0, 0, 0);
        for _ in 0..3_000 {
            // A map in no order, with names that may come twice, and counts around every size.
            let map = |below: Below, value: Make| {
                let entries: Vec<_> = (0..below(5)).map(|_| format!("\"{}\":{}", names[below(names.len())], value(below))).collect();
                format!("{{{}}}", entries.join(","))
            };
            let mut count = |below: Below| {
                let edge = 1u64.checked_shl(7 * below(10) as u32).unwrap_or(u64::MAX);
                [edge - 1, edge, edge + 1, u64::MAX, 0, below(400) as u64][below(6)].to_string()
            };
            let dates = |below: Below, value: Make| {
                let days: Vec<_> = (0..below(4)).map(|_| format!("\"1970-01-1{}\":{}", below(5), value(below))).collect();
                format!("{{{}}}", days.join(","))
            };
            let days = dates(&mut below, &mut |below| format!(r#"{{"keys_total":{},"keys":{},"mouse":{{"left":{}}}}}"#, count(below), map(below, &mut count), count(below)));
            let apps = dates(&mut below, &mut |below| map(below, &mut count));
            let app_keys = dates(&mut below, &mut |below| map(below, &mut |below| map(below, &mut count)));
            let mut file = format!(r#"{{"days":{days},"apps":{apps},"app_keys":{app_keys}}}"#).into_bytes();
            match below(4) {
                0 => file.truncate(below(file.len())),
                1 => {
                    let at = below(file.len());
                    file[at] = b"0,:}{\"x\xff"[below(8)];
                }
                _ => {}
            }
            let unpacked = serde_json::from_slice::<DaysUnpacked>(&file).map(|days| serde_json::to_string(&days).unwrap());
            let packed = DaysSaved::read(&file).map(|days| serde_json::to_string(&days).unwrap());
            assert_eq!(packed.as_ref().ok(), unpacked.as_ref().ok(), "{}", String::from_utf8_lossy(&file));
            match packed {
                Ok(saved) => (read, out_of_order) = (read + 1, out_of_order + u32::from(saved.as_bytes() != file)),
                Err(_) => refused += 1,
            }
        }
        assert!(read > 1_500 && refused > 500 && out_of_order > 500, "{read} read, {refused} refused, {out_of_order} not as saved");
    }

    #[test]
    fn a_change_to_any_count_or_name_is_noticed() {
        let file = r#"{"days":{"1970-01-11":{"keys_total":7,"keys":{"F99":300,"KeyA":7},"mouse":{"left":1,"right":0,"middle":0,"back":0,"forward":0,"wheel":0,"hwheel":0,"distance_px":9}}},"apps":{"1970-01-11":{"code.exe":5}}}"#;
        let days = DaysSaved::read(file.as_bytes()).unwrap();
        assert!(days.is_saved_as(file.as_bytes()));
        for at in 0..file.len() {
            let mut other = file.as_bytes().to_vec();
            other[at] ^= 1;
            assert!(!days.is_saved_as(&other), "byte {at}");
            assert!(!days.is_saved_as(&file.as_bytes()[..at]), "cut off at {at}");
        }
        assert!(!days.is_saved_as(format!("{file} ").as_bytes()));
    }

    #[test]
    fn days_saved_before_apps_were_kept_still_load() {
        let saved: DaysSaved = serde_json::from_str(r#"{"days":{"1970-01-11":{"keys_total":1,"keys":{"KeyA":1}}}}"#).unwrap();
        let view = DayLog::new(saved, Tally::default(), 11).view(Tally::default());
        assert_eq!(view.past[&10].keys.get("KeyA").unwrap(), 1);
        assert!(!view.has_apps());
        assert!(!view.has_app_keys());
        assert!(!view.has_shortcuts());
    }
}
