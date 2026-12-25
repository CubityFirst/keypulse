//! Counts added up over many days, for the window. It redraws up to five times a second while you
//! type, and adding up years of days each time is slow. Only today changes, so [`Sums`] remembers
//! what the days before it came to and adds today's counts to that.
//!
//! The answers are always [`DaysView`]'s own: each of its sums has one here with the same name.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use crate::history::{AppCounts, Day, DaysView, PastAppKeys, PastCounts, PastTally, ShortcutCounts, busiest};
use crate::stats::Tally;

/// The first and last day added up, or `None` for every day kept.
type Days = Option<(Day, Day)>;

/// The last answer to each question the window asks, without today's counts.
#[derive(Default)]
pub struct Sums {
    tally: Last<PastTally, Tally>,
    app_tally: Last<PastAppKeys, Tally>,
    apps_with_keys: Last<PastAppKeys, AppCounts>,
    apps: Last<PastCounts, AppCounts>,
    shortcuts: Last<PastCounts, ShortcutCounts>,
}

impl Sums {
    /// [`DaysView::tally`].
    pub fn tally(&self, days: &DaysView, span: Days) -> Tally {
        if span.is_none() {
            return days.lifetime.clone();
        }
        let mut sum = self.tally.get(&days.past, span, "", || before_today(days).tally(span));
        if covers(span, days.today) {
            sum.add(&days.current);
        }
        sum
    }

    /// [`DaysView::app_tally`].
    pub fn app_tally(&self, days: &DaysView, app: &str, span: Days) -> Tally {
        let mut sum = self.app_tally.get(&days.app_keys_past, span, app, || before_today(days).app_tally(app, span));
        if covers(span, days.today)
            && let Some(keys) = days.app_keys_current.get(app)
        {
            add(&mut sum.keys, keys.iter().map(|(code, &n)| (code, n)));
            sum.keys_total += keys.values().sum::<u64>();
        }
        sum
    }

    /// [`DaysView::apps_with_keys`].
    pub fn apps_with_keys(&self, days: &DaysView, span: Days) -> Vec<(String, u64)> {
        let mut sum = self.apps_with_keys.get(&days.app_keys_past, span, "", || before_today(days).apps_with_keys(span).into_iter().collect());
        if covers(span, days.today) {
            add(&mut sum, days.app_keys_current.iter().map(|(app, keys)| (app, keys.values().sum())));
        }
        busiest(sum)
    }

    /// [`DaysView::apps`].
    pub fn apps(&self, days: &DaysView, span: Days) -> Vec<(String, u64)> {
        let mut sum = self.apps.get(&days.apps_past, span, "", || before_today(days).apps(span).into_iter().collect());
        if covers(span, days.today) {
            add(&mut sum, days.apps_current.iter().map(|(app, &n)| (app, n)));
        }
        busiest(sum)
    }

    /// [`DaysView::shortcuts`].
    pub fn shortcuts(&self, days: &DaysView, span: Days) -> Vec<(String, u64)> {
        let mut sum = self.shortcuts.get(&days.shortcuts_past, span, "", || before_today(days).shortcuts(span).into_iter().collect());
        if covers(span, days.today) {
            add(&mut sum, days.shortcuts_current.iter().map(|(shortcut, &n)| (shortcut, n)));
        }
        busiest(sum)
    }

    /// Drops what was added up from other days than `days`, so nothing outlives what it came from.
    /// Call on every redraw: what's asked for is checked anyway, but the rest would stay in memory
    /// after its days were cleared.
    pub fn keep_only(&self, days: &DaysView) {
        self.tally.keep_only(&days.past);
        self.app_tally.keep_only(&days.app_keys_past);
        self.apps_with_keys.keep_only(&days.app_keys_past);
        self.apps.keep_only(&days.apps_past);
        self.shortcuts.keep_only(&days.shortcuts_past);
    }

    /// How many answers are remembered.
    #[cfg(test)]
    pub fn remembered(&self) -> usize {
        fn one<D, T>(last: &Last<D, T>) -> usize {
            usize::from(last.0.borrow().is_some())
        }
        one(&self.tally) + one(&self.app_tally) + one(&self.apps_with_keys) + one(&self.apps) + one(&self.shortcuts)
    }
}

/// `days` with nothing counted today.
fn before_today(days: &DaysView) -> DaysView {
    DaysView {
        past: days.past.clone(),
        today: days.today,
        apps_past: days.apps_past.clone(),
        app_keys_past: days.app_keys_past.clone(),
        shortcuts_past: days.shortcuts_past.clone(),
        ..DaysView::default()
    }
}

fn covers(span: Days, day: Day) -> bool {
    span.is_none_or(|(first, last)| (first..=last).contains(&day))
}

fn add<'a>(sum: &mut BTreeMap<String, u64>, more: impl Iterator<Item = (&'a String, u64)>) {
    for (name, n) in more {
        *sum.entry(name.clone()).or_default() += n;
    }
}

/// The last sum over past days: what was asked, and what it came to.
struct Last<D, T>(RefCell<Option<Asked<D, T>>>);

struct Asked<D, T> {
    /// The days added up, told apart by address. Weak, so cleared days are still freed; and while
    /// it's here no other days can get that address, nor can these be changed at it
    /// ([`Arc::make_mut`] moves them first).
    past: Weak<BTreeMap<Day, D>>,
    span: Days,
    app: String,
    sum: T,
}

impl<D, T> Default for Last<D, T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<D, T> Asked<D, T> {
    fn is_from(&self, past: &Arc<BTreeMap<Day, D>>) -> bool {
        std::ptr::eq(self.past.as_ptr(), Arc::as_ptr(past))
    }
}

impl<D, T: Clone> Last<D, T> {
    /// The sum over `span` of `past` (for `app`, if it's one app's), from `add_up` unless it was
    /// the last one asked for.
    fn get(&self, past: &Arc<BTreeMap<Day, D>>, span: Days, app: &str, add_up: impl FnOnce() -> T) -> T {
        let mut last = self.0.borrow_mut();
        if let Some(asked) = &*last
            && asked.is_from(past)
            && asked.span == span
            && asked.app == app
        {
            return asked.sum.clone();
        }
        let sum = add_up();
        *last = Some(Asked { past: Arc::downgrade(past), span, app: app.to_owned(), sum: sum.clone() });
        sum
    }

    fn keep_only(&self, past: &Arc<BTreeMap<Day, D>>) {
        self.0.borrow_mut().take_if(|asked| !asked.is_from(past));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{AppKeys, DayLog};

    /// Random numbers below `n`, the same ones every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    const APPS: [&str; 5] = ["code.exe", "discord.exe", "game.exe", "slack.exe", "never.exe"];
    const CODES: [&str; 4] = ["KeyA", "KeyB", "Enter", "Space"];

    fn random_tally(r: &mut Random) -> Tally {
        let mut tally = Tally::default();
        for code in &CODES[..r.below(5) as usize] {
            tally.keys.insert((*code).to_owned(), 1 + r.below(50));
        }
        tally.keys_total = tally.keys.values().sum();
        tally.mouse.left = r.below(9);
        tally.mouse.wheel = r.below(9);
        tally.mouse.distance_px = r.below(9000);
        tally
    }

    /// Every sum, for `spans`, as [`Sums`] answers and as adding everything up again does.
    fn check(sums: &Sums, days: &DaysView, spans: &[Days], what: &str) {
        let one_app = |app: &str, span| assert_eq!(sums.app_tally(days, app, span), days.app_tally(app, span), "{what}: app_tally {app} {span:?}");
        one_app("game.exe", None); // What the last check ended with.
        for &span in spans {
            // Twice: worked out, then remembered.
            for _ in 0..2 {
                assert_eq!(sums.tally(days, span), days.tally(span), "{what}: tally {span:?}");
                assert_eq!(sums.apps(days, span), days.apps(span), "{what}: apps {span:?}");
                assert_eq!(sums.apps_with_keys(days, span), days.apps_with_keys(span), "{what}: apps_with_keys {span:?}");
                assert_eq!(sums.shortcuts(days, span), days.shortcuts(span), "{what}: shortcuts {span:?}");
            }
            for app in APPS {
                one_app(app, span);
                one_app(app, span);
            }
        }
        one_app("game.exe", None);
        for app in APPS {
            assert_eq!(days.has_kept(app), days.kept(app).is_some(), "{what}: has_kept {app}");
        }
    }

    /// One [`Sums`] through anything that can happen to the days, in any order.
    #[test]
    fn always_what_adding_it_all_up_again_gives() {
        for seed in 1..=60 {
            let mut r = Random(0x9e37_79b9_7f4a_7c15 ^ seed);
            let sums = Sums::default();
            let mut today = 100;
            let mut log = DayLog::new(Default::default(), Tally::default(), today);
            let mut counted = Tally::default();
            let mut shown = log.view(Tally::default());
            for step in 0..60 {
                let what = match r.below(16) {
                    0..=5 => {
                        counted.add(&random_tally(&mut r));
                        log.credit(&counted, today);
                        let app = APPS[r.below(4) as usize].to_owned();
                        // Now and then only one of the two, as an edited file could have it.
                        let (apps, keys) = (r.below(5) > 0, r.below(5) > 0);
                        let apps = if apps { [(app.clone(), r.below(40))].into() } else { AppCounts::new() };
                        let keys = if keys { [(app, random_tally(&mut r).keys)].into() } else { AppKeys::new() };
                        log.credit_apps(&apps, &keys, today);
                        log.credit_shortcuts(&[(format!("Ctrl+{}", CODES[r.below(4) as usize]), r.below(9))].into(), today);
                        "typing"
                    }
                    6..=9 => {
                        today += 1 + r.below(3) as Day;
                        log.credit(&counted, today);
                        "midnight"
                    }
                    10 => {
                        today -= r.below(5) as Day;
                        log.credit(&counted, today);
                        "the clock set back"
                    }
                    11 => {
                        let app = APPS[r.below(5) as usize];
                        log.forget_app(app);
                        "an app forgotten"
                    }
                    12 => {
                        // The window forgets it in its own copy first, which nobody else may hold.
                        if r.below(2) == 0 {
                            log = DayLog::new(log.to_saved(), counted.clone(), today);
                        }
                        shown.forget_app(APPS[r.below(5) as usize]);
                        check(&sums, &shown, &[None, Some((today - 6, today))], "an app forgotten in the window");
                        "after that"
                    }
                    13 => {
                        match r.below(3) {
                            0 => log.clear(),
                            1 => log.clear_apps(),
                            _ => log.clear_shortcuts(),
                        }
                        "cleared"
                    }
                    14 => {
                        log = DayLog::new(log.to_saved(), counted.clone(), today);
                        "restored"
                    }
                    _ => {
                        log.sealed(&counted, today);
                        counted = Tally::default();
                        "sealed"
                    }
                };
                shown = log.view(random_tally(&mut r));
                if r.below(2) == 0 {
                    sums.keep_only(&shown);
                }
                let first = 90 + r.below(60) as Day;
                let picked = Some((first, first + r.below(40) as Day));
                let week = Some((today - 6, today));
                check(&sums, &shown, &[None, week, picked, Some((today, today)), Some((today - 1, today - 1)), None], &format!("seed {seed}, step {step}, {what}"));
            }
        }
    }

    #[test]
    fn past_days_are_added_up_once() {
        let days = DaysView::demo(100);
        let (last, today) = (Last::<PastTally, u64>::default(), Some((1, 100)));
        let again = || -> u64 { panic!("added up again") };
        assert_eq!(last.get(&days.past, today, "", || 5), 5);
        assert_eq!(last.get(&days.clone().past, today, "", again), 5, "the window gets a new view every second");
        assert_eq!(last.get(&days.past, None, "", || 6), 6, "another span");
        assert_eq!(last.get(&days.past, None, "code.exe", || 7), 7, "another app");
        assert_eq!(last.get(&Arc::new((*days.past).clone()), None, "code.exe", || 8), 8, "other days");
    }

    /// Nobody else holds the days here, so forgetting an app changes them where they are.
    #[test]
    fn days_changed_in_place_are_added_up_again() {
        let mut days = DaysView::demo(100);
        let sums = Sums::default();
        assert!(sums.apps(&days, None).iter().any(|(app, _)| app == "discord.exe"));
        assert!(sums.app_tally(&days, "discord.exe", None).keys_total > 0);
        assert!(sums.apps_with_keys(&days, None).iter().any(|(app, _)| app == "discord.exe"));
        assert_eq!((Arc::strong_count(&days.apps_past), Arc::strong_count(&days.app_keys_past)), (1, 1));
        days.forget_app("discord.exe");
        assert!(!sums.apps(&days, None).iter().any(|(app, _)| app == "discord.exe"));
        assert_eq!(sums.app_tally(&days, "discord.exe", None), Tally::default());
        assert!(!sums.apps_with_keys(&days, None).iter().any(|(app, _)| app == "discord.exe"));
    }

    #[test]
    fn nothing_is_kept_of_cleared_days() {
        let mut days = DaysView::demo(100);
        let sums = Sums::default();
        let ask = |days: &DaysView| {
            sums.tally(days, Some((1, 100)));
            sums.apps(days, None);
            sums.apps_with_keys(days, None);
            sums.app_tally(days, "code.exe", None);
            sums.shortcuts(days, None);
        };
        ask(&days);
        sums.keep_only(&days);
        assert_eq!(sums.remembered(), 5, "the same days");
        days.shortcuts_past = Arc::default();
        sums.keep_only(&days);
        assert_eq!(sums.remembered(), 4);
        (days.apps_past, days.app_keys_past) = Default::default();
        sums.keep_only(&days);
        assert_eq!(sums.remembered(), 1);
        let gone = Arc::downgrade(&days.past);
        days.past = Arc::default();
        assert!(gone.upgrade().is_none(), "remembering a sum doesn't keep its days");
        sums.keep_only(&days);
        assert_eq!(sums.remembered(), 0);
    }
}
