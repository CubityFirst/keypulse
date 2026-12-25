//! The Trends page's numbers: counts per day, week or month over a span of days, the best day,
//! and streaks. All of it comes from the counts per day kept on this computer
//! ([`crate::history`]), so it goes back only as far as they do; the lifetime totals go further.

use crate::history::{self, Day, DaysView};
use crate::stats::MouseTally;

/// What the chart counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Metric {
    #[default]
    Keys,
    Clicks,
    Scroll,
    Travel,
}

impl Metric {
    pub const EVERY: [Metric; 4] = [Metric::Keys, Metric::Clicks, Metric::Scroll, Metric::Travel];

    pub fn label(self) -> &'static str {
        match self {
            Metric::Keys => "Keys",
            Metric::Clicks => "Clicks",
            Metric::Scroll => "Scroll",
            Metric::Travel => "Travel",
        }
    }
}

/// Which days the page covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    /// The last 7 days, today included.
    Week,
    /// The last 30 days, today included.
    #[default]
    Month,
    /// The last 90 days, today included.
    Quarter,
    /// The last 365 days, today included.
    Year,
    /// Every day kept.
    All,
    /// From one day to another, both included.
    Custom,
}

impl Span {
    pub const EVERY: [Span; 6] = [Span::Week, Span::Month, Span::Quarter, Span::Year, Span::All, Span::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Span::Week => "Week",
            Span::Month => "Month",
            Span::Quarter => "3 months",
            Span::Year => "Year",
            Span::All => "All",
            Span::Custom => "Custom",
        }
    }

    /// The first and last day covered. `custom` is the picked span, cut to the days that could
    /// have counts; `None` when none could, or while `custom` isn't two real dates.
    pub fn days(self, days: &DaysView, custom: Option<(Day, Day)>) -> Option<(Day, Day)> {
        let today = days.today;
        let first_kept = days.past.keys().next().copied().unwrap_or(today).min(today);
        match self {
            Span::Week => Some((today - 6, today)),
            Span::Month => Some((today - 29, today)),
            Span::Quarter => Some((today - 89, today)),
            Span::Year => Some((today - 364, today)),
            Span::All => Some((first_kept, today)),
            Span::Custom => {
                let (a, b) = custom?;
                let (first, last) = (a.min(b).max(first_kept), a.max(b).min(today));
                (first <= last).then_some((first, last))
            }
        }
    }
}

/// How many days one bar covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Day,
    /// Monday to Sunday.
    Week,
    Month,
}

impl Unit {
    /// The finest unit whose bars aren't too thin to tell apart over `days` days.
    fn fitting(days: i64) -> Self {
        match days {
            ..=92 => Unit::Day,
            93..=731 => Unit::Week,
            _ => Unit::Month,
        }
    }

    /// The last day of the unit `day` is in.
    fn end(self, day: Day) -> Day {
        match self {
            Unit::Day => day,
            Unit::Week => day + 6 - weekday(day),
            Unit::Month => match history::civil(day) {
                (y, 12, _) => history::from_civil(y + 1, 1, 1) - 1,
                (y, m, _) => history::from_civil(y, m + 1, 1) - 1,
            },
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Unit::Day => "per day",
            Unit::Week => "per week",
            Unit::Month => "per month",
        }
    }
}

/// Totals without the counts per key, so adding up years of days stays cheap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub keys: u64,
    pub clicks: u64,
    pub scroll: u64,
    pub travel_px: u64,
}

impl Counts {
    fn of(keys: u64, mouse: &MouseTally) -> Self {
        Self { keys, clicks: mouse.clicks(), scroll: mouse.wheel + mouse.hwheel, travel_px: mouse.distance_px }
    }

    /// As [`crate::stats::Tally::has_input`].
    fn has_input(self) -> bool {
        self.keys > 0 || self.clicks > 0 || self.scroll > 0
    }

    pub fn get(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Keys => self.keys,
            Metric::Clicks => self.clicks,
            Metric::Scroll => self.scroll,
            Metric::Travel => self.travel_px,
        }
    }

    fn add(&mut self, other: Self) {
        self.keys += other.keys;
        self.clicks += other.clicks;
        self.scroll += other.scroll;
        self.travel_px += other.travel_px;
    }
}

/// One bar: the counts from `first` to `last`, both included. The first and last bars stop at
/// the span's edges, so they can cover less than a whole week or month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    pub first: Day,
    pub last: Day,
    pub counts: Counts,
}

/// The counts over a span of days, oldest bar first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trend {
    pub unit: Unit,
    pub bars: Vec<Bar>,
    pub total: Counts,
    /// Days with any of the metric, and the busiest of them (the latest, if several tie).
    pub active_days: u64,
    pub best: Option<(Day, u64)>,
}

impl Trend {
    pub fn new(days: &DaysView, (first, last): (Day, Day), metric: Metric) -> Self {
        let unit = Unit::fitting(last - first + 1);
        let mut trend = Self { unit, bars: Vec::new(), total: Counts::default(), active_days: 0, best: None };
        let mut day = first;
        while day <= last {
            let end = unit.end(day).min(last);
            trend.bars.push(Bar { first: day, last: end, counts: Counts::default() });
            day = end + 1;
        }
        for (day, counts) in every_day(days).filter(|(day, _)| (first..=last).contains(day)) {
            trend.total.add(counts);
            let i = trend.bars.partition_point(|bar| bar.last < day);
            trend.bars[i].counts.add(counts);
            let n = counts.get(metric);
            if n > 0 {
                trend.active_days += 1;
                if trend.best.is_none_or(|(_, best)| n >= best) {
                    trend.best = Some((day, n));
                }
            }
        }
        trend
    }

    /// The average over the days with any of the metric, so days away don't drag it down.
    pub fn average(&self, metric: Metric) -> u64 {
        let days = self.active_days.max(1);
        (self.total.get(metric) + days / 2) / days
    }

    pub fn is_empty(&self) -> bool {
        self.total == Counts::default()
    }
}

/// Every day kept, oldest first, today last. Days after today, from a clock that was wrong,
/// are left out.
fn every_day(days: &DaysView) -> impl Iterator<Item = (Day, Counts)> {
    let today = Counts::of(days.current.keys_total, &days.current.mouse);
    days.past.range(..days.today).map(|(&day, t)| (day, Counts::of(t.keys_total, &t.mouse))).chain([(days.today, today)])
}

/// Days in a row with something typed, clicked or scrolled: the run going on now, and the
/// longest. A run isn't over until a whole day passes, so today counts only once it has input.
pub fn streaks(days: &DaysView) -> (u64, u64) {
    let (mut run, mut longest, mut previous) = (0, 0, None);
    for (day, _) in every_day(days).filter(|(_, counts)| counts.has_input()) {
        run = if previous == Some(day - 1) { run + 1 } else { 1 };
        longest = longest.max(run);
        previous = Some(day);
    }
    let going = previous.is_some_and(|last| last >= days.today - 1);
    (if going { run } else { 0 }, longest)
}

/// Round numbers to draw lines at, up to `most`: two to four of them, or none at zero.
/// `whole` keeps them whole numbers.
pub fn ticks(most: f64, whole: bool) -> Vec<f64> {
    if most <= 0.0 {
        return Vec::new();
    }
    let power = 10f64.powf((most / 2.0).log10().floor());
    let step = [5.0, 2.0, 1.0].into_iter().map(|n| n * power).find(|step| most / step >= 2.0).unwrap_or(power);
    let step = if whole { step.max(1.0) } else { step };
    (1..).map(|i| i as f64 * step).take_while(|&t| t <= most * 1.000_001).collect()
}

/// Monday is 0. 1970-01-01 was a Thursday.
fn weekday(day: Day) -> i64 {
    (day + 3).rem_euclid(7)
}

fn month_name(m: u32) -> &'static str {
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1]
}

/// `18 Dec`, with the year when it isn't `today`'s.
pub fn short_date(day: Day, today: Day) -> String {
    let (y, m, d) = history::civil(day);
    if y == history::civil(today).0 { format!("{d} {}", month_name(m)) } else { format!("{d} {} {y}", month_name(m)) }
}

/// `Fri 18 Dec`, with the year when it isn't `today`'s.
pub fn long_date(day: Day, today: Day) -> String {
    let name = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][weekday(day) as usize];
    format!("{name} {}", short_date(day, today))
}

/// `Dec 2026`.
pub fn month(day: Day) -> String {
    let (y, m, _) = history::civil(day);
    format!("{} {y}", month_name(m))
}

/// `Fri 18 Dec`, or `14 Dec – 18 Dec`.
pub fn dates(first: Day, last: Day, today: Day) -> String {
    if first == last { long_date(first, today) } else { format!("{} – {}", short_date(first, today), short_date(last, today)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::from_civil;
    use crate::stats::Tally;
    use std::sync::Arc;

    fn typed(keys: u64) -> Tally {
        let mut t = Tally { keys_total: keys, ..Tally::default() };
        t.mouse.left = keys / 10;
        t
    }

    fn view(today: Day, current: u64, past: &[(Day, u64)]) -> DaysView {
        let past = past.iter().map(|&(day, n)| (day, (&typed(n)).into())).collect();
        DaysView { today, current: typed(current), past: Arc::new(past), ..DaysView::default() }
    }

    #[test]
    fn a_month_has_a_bar_a_day_with_totals_and_the_best_day() {
        let today = from_civil(2026, 12, 18);
        let days = view(today, 100, &[(today - 40, 9_999), (today - 29, 50), (today - 3, 300), (today - 1, 300)]);
        let trend = Trend::new(&days, Span::Month.days(&days, None).unwrap(), Metric::Keys);
        assert_eq!((trend.unit, trend.bars.len()), (Unit::Day, 30));
        assert_eq!((trend.bars[0].first, trend.bars[0].counts.keys), (today - 29, 50));
        assert_eq!((trend.bars[29].last, trend.bars[29].counts.keys), (today, 100));
        assert_eq!((trend.total.keys, trend.total.clicks), (750, 75), "the day before the span is left out");
        assert_eq!(trend.best, Some((today - 1, 300)), "the latest of a tie");
        assert_eq!((trend.active_days, trend.average(Metric::Keys)), (4, 188), "days away don't count");

        let clicks = Trend::new(&days, (today, today), Metric::Clicks);
        assert_eq!((clicks.bars.len(), clicks.best), (1, Some((today, 10))));
        assert!(Trend::new(&days, (today - 20, today - 10), Metric::Keys).is_empty());
    }

    #[test]
    fn long_spans_are_grouped_by_calendar_week_then_month() {
        let today = from_civil(2026, 12, 18); // a Friday
        let days = view(today, 5, &[(from_civil(2024, 1, 31), 7), (today - 4, 1), (today - 5, 2)]);
        let year = Trend::new(&days, Span::Year.days(&days, None).unwrap(), Metric::Keys);
        assert_eq!(year.unit, Unit::Week);
        let [.., before, this] = &year.bars[..] else { panic!("too few bars") };
        assert_eq!((this.first, this.last, this.counts.keys), (today - 4, today, 6), "Monday to today");
        assert_eq!((before.last - before.first, before.counts.keys), (6, 2));

        let all = Trend::new(&days, Span::All.days(&days, None).unwrap(), Metric::Keys);
        assert_eq!((all.unit, all.bars.len()), (Unit::Month, 36));
        assert_eq!((all.bars[0].last, all.bars[1].first), (from_civil(2024, 1, 31), from_civil(2024, 2, 1)));
        assert_eq!(all.bars[1].last, from_civil(2024, 2, 29));
        assert_eq!(all.bars[11].last, from_civil(2024, 12, 31));
        for trend in [year, all] {
            assert!(trend.bars.windows(2).all(|w| w[0].last + 1 == w[1].first), "no gaps or overlaps");
            assert_eq!(trend.bars.iter().map(|b| b.counts.keys).sum::<u64>(), trend.total.keys);
        }
    }

    #[test]
    fn custom_spans_are_cut_to_days_that_could_have_counts() {
        let days = view(100, 1, &[(90, 1)]);
        let custom = |span| Span::Custom.days(&days, span);
        assert_eq!(custom(Some((99, 95))), Some((95, 99)), "backwards spans are flipped");
        assert_eq!(custom(Some((-700_000, 2_900_000))), Some((90, 100)));
        assert_eq!(custom(Some((1, 5))), None);
        assert_eq!(custom(None), None, "not a real date");
        assert_eq!(Span::All.days(&view(100, 0, &[]), None), Some((100, 100)), "the first day");
    }

    #[test]
    fn streaks_last_until_a_whole_day_is_missed() {
        assert_eq!(streaks(&view(100, 0, &[])), (0, 0));
        assert_eq!(streaks(&view(100, 5, &[])), (1, 1));
        let past = [(90, 1), (91, 1), (92, 1), (98, 1), (99, 1)];
        assert_eq!(streaks(&view(100, 1, &past)), (3, 3));
        assert_eq!(streaks(&view(100, 0, &past)), (2, 3), "nothing yet today doesn't end it");
        assert_eq!(streaks(&view(101, 0, &past)), (0, 3));
        assert_eq!(streaks(&view(101, 1, &past)), (1, 3));

        // Pointer travel alone isn't being there, and days after today are a wrong clock.
        let mut days = view(100, 0, &[(99, 1), (200, 1)]);
        days.current.mouse.distance_px = 500;
        assert_eq!(streaks(&days), (1, 1));
    }

    #[test]
    fn ticks_are_round_and_few() {
        assert_eq!(ticks(12_480.0, true), [5_000.0, 10_000.0]);
        assert_eq!(ticks(9_900.0, true), [2_000.0, 4_000.0, 6_000.0, 8_000.0]);
        assert_eq!(ticks(1.0, true), [1.0]);
        assert!(ticks(0.0, true).is_empty());
        for most in 1..5_000 {
            let n = ticks(most as f64, true).len();
            assert!((1..=4).contains(&n) && (n >= 2 || most == 1), "{most}: {n}");
        }
        assert_eq!(ticks(0.5, false).len(), 2);
    }

    #[test]
    fn dates_name_the_year_only_when_its_another_one() {
        let today = from_civil(2026, 12, 18);
        assert_eq!(long_date(today, today), "Fri 18 Dec");
        assert_eq!(dates(today, today, today), "Fri 18 Dec");
        assert_eq!(dates(today - 4, today, today), "14 Dec – 18 Dec");
        assert_eq!(short_date(from_civil(2025, 1, 2), today), "2 Jan 2025");
        assert_eq!(month(today), "Dec 2026");
    }
}
