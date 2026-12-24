//! Global input capture. The platform module installs OS hooks and forwards raw events to
//! [`Input`], which turns them into counts and glows.
//!
//! Only counts leave this module: no characters, no key order, no timing. The one exception
//! is Advanced Tracking, which is off unless turned on in Settings: while it's on, each key
//! press and its context goes to [`crate::words`] as a [`TextEvent`], to be counted as words
//! on this computer.
//!
//! With app tracking on (also off by default), each counted press also notes the foreground
//! window and which key it was, which the sync thread later resolves to an app name with
//! [`window_app`], leaving out password managers ([`PRIVATE_APPS`]) and the apps excluded in
//! Settings ([`crate::exclude`]).
//!
//! With shortcut counting on (also off by default), a press with Ctrl, Alt or Win held is noted
//! for [`crate::shortcuts`], which counts it on this computer unless it typed a character or was
//! in one of those apps.
//!
//! Pointer positions go to the heatmaps ([`crate::heatmap`]), which bin them per display and
//! keep them on this computer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc::Sender;

use crate::heatmap::{Event, LINGER_CAP_MS, Monitor};
use crate::keyboard::{self, GLOW_WHEEL, MouseButton, glow_for_button};
use crate::shortcuts::{self, Mods, Press};
use crate::stats::Shared;
use crate::words::Edit;

#[cfg(windows)]
mod text_windows;
#[cfg(windows)]
mod windows;

/// Password managers, by executable name (lower case). What's typed in them is never read as
/// text or credited to an app: even counts per key would hint at a master password.
pub const PRIVATE_APPS: &[&str] = &[
    "1password.exe",
    "bitwarden.exe",
    "dashlane.exe",
    "enpass.exe",
    "keepass.exe",
    "keepassxc.exe",
    "keeper.exe",
    "lastpass.exe",
    "nordpass.exe",
    "proton pass.exe",
    "roboform.exe",
];

/// What presses in a window are counted under when its app can't be named, such as one that closed
/// straight away.
pub const UNKNOWN_APP: &str = "unknown";

/// Whether `app` (executable name) is one of [`PRIVATE_APPS`]. To ask whether an app is left out,
/// use [`Shared::excludes`], which knows the ones excluded in Settings too.
pub fn is_private_app(app: &str) -> bool {
    PRIVATE_APPS.contains(&app)
}

/// Starts capturing keyboard and mouse input system-wide. While Advanced Tracking is on, key
/// presses and clicks also go to `text`. Click positions and pointer rests go to `heat`.
pub fn start(shared: Arc<Shared>, text: Sender<TextEvent>, heat: Sender<Event>) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::start(Input::new(shared).with_text(text).with_heat(heat))
    }
    #[cfg(not(windows))]
    {
        let _ = (shared, text, heat);
        Err("Global input capture is only implemented on Windows so far.".into())
    }
}

/// The connected displays in physical pixels, matching the coordinates the hook reports.
pub fn monitors() -> Vec<Monitor> {
    #[cfg(windows)]
    {
        windows::monitors()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// A key press as Advanced Tracking captures it on the hook thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub vk: u16,
    pub scan: u16,
    pub extended: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
    /// The foreground window's keyboard layout (`HKL`).
    pub layout: usize,
    /// The foreground process.
    pub pid: u32,
    /// The focused control (`HWND`), or the foreground window.
    pub focus: usize,
    /// The hook's millisecond clock (wraps).
    pub time_ms: u32,
    /// An auto-repeat: the key was already down and has been held past the repeat delay.
    pub repeat: bool,
    /// [`Shared::advanced_toggles`] when captured; set by [`Input::text`].
    pub generation: u64,
}

/// What the hook sends the words thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEvent {
    Key(Stroke),
    /// A mouse button went down, which may move the text cursor.
    Click { generation: u64 },
}

impl TextEvent {
    /// Which switching of Advanced Tracking this was captured under. The words thread drops
    /// events from before the latest switch.
    pub fn generation(&self) -> u64 {
        match self {
            TextEvent::Key(s) => s.generation,
            TextEvent::Click { generation } => *generation,
        }
    }
}

/// Reads an event as an edit to the text being typed, with the key press behind it.
pub fn interpret(event: &TextEvent) -> Option<(Edit, Option<Stroke>)> {
    match event {
        TextEvent::Click { .. } => Some((Edit::Break, None)),
        #[cfg(windows)]
        TextEvent::Key(s) => text_windows::interpret(s).map(|edit| (edit, Some(*s))),
        #[cfg(not(windows))]
        TextEvent::Key(_) => None,
    }
}

/// The executable name (lower case) of the app a [`Stroke`] was typed in, from its `pid` and
/// `focus`. Store apps report the app itself, like [`window_app`].
pub fn typed_app(pid: u32, focus: usize) -> Option<String> {
    #[cfg(windows)]
    {
        windows::typed_app(pid, focus)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, focus);
        None
    }
}

/// Whether the focused control is a password box the OS can identify.
pub fn is_password_field(focus: usize) -> bool {
    #[cfg(windows)]
    {
        text_windows::is_password_field(focus)
    }
    #[cfg(not(windows))]
    {
        let _ = focus;
        false
    }
}

/// The executable name (lower case, e.g. `code.exe`) of the app that owns `window`, a window
/// handle from [`Input::typed_in`]. Store apps report the app itself, not their frame host.
pub fn window_app(window: usize) -> Option<String> {
    #[cfg(windows)]
    {
        windows::window_app(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Whether `press` types a character on its keyboard layout, so it isn't a shortcut.
pub fn types_text(press: &Press) -> bool {
    #[cfg(windows)]
    {
        text_windows::types_text(press)
    }
    #[cfg(not(windows))]
    {
        press.mods.ctrl && press.mods.alt
    }
}

/// A press [`Input::key`] counted (not a release or an auto-repeat).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counted {
    /// Which key, as an index into [`keyboard::KEYS`]; `None` for keys the keyboard doesn't draw.
    pub key: Option<usize>,
}

/// Number of key-state slots: 9-bit scan ids, plus 256 virtual-key ids for scan-less events.
const KEY_SLOTS: usize = 0x300;
/// One wheel notch in Windows delta units.
const WHEEL_DELTA: i32 = 120;
/// Pointer jumps larger than this (warps, remote sessions) are not counted as travel.
const MAX_STEP_PX: f64 = 4000.0;

/// Turns raw OS events into counts and glows. Called from the hook thread only, but uses
/// atomics throughout so it stays `Sync` without locks.
pub struct Input {
    shared: Arc<Shared>,
    down: Box<[AtomicBool]>,
    wheel_rest: [AtomicI32; 2],
    last_pos: AtomicU64,
    /// When the pointer arrived at `last_pos`, in the hook's millisecond clock.
    last_move_ms: AtomicU32,
    has_pos: AtomicBool,
    travel_rest: AtomicU64,
    text: Option<Sender<TextEvent>>,
    heat: Option<Sender<Event>>,
}

impl Input {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            down: (0..KEY_SLOTS).map(|_| AtomicBool::new(false)).collect(),
            wheel_rest: Default::default(),
            last_pos: AtomicU64::new(0),
            last_move_ms: AtomicU32::new(0),
            has_pos: AtomicBool::new(false),
            travel_rest: AtomicU64::new(0f64.to_bits()),
            text: None,
            heat: None,
        }
    }

    pub fn with_text(mut self, text: Sender<TextEvent>) -> Self {
        self.text = Some(text);
        self
    }

    pub fn with_heat(mut self, heat: Sender<Event>) -> Self {
        self.heat = Some(heat);
        self
    }

    fn heat(&self, event: Event) {
        if let Some(tx) = &self.heat {
            let _ = tx.send(event);
        }
    }

    /// The switch generation to stamp on an event, if Advanced Tracking wants input right now.
    ///
    /// The generation is read before the on/off state, and the switch writes them in the
    /// opposite order ([`crate::State::set_advanced`]). So any switch after this call leaves the
    /// event with an outdated generation, and the words thread drops it.
    pub fn text_generation(&self) -> Option<u64> {
        self.text.as_ref()?;
        let generation = self.shared.advanced_toggles.load(SeqCst);
        self.shared.advanced.load(SeqCst).then_some(generation)
    }

    /// Hands an event to the words thread, stamped with `generation` from
    /// [`Self::text_generation`] (taken before the event was captured).
    pub fn text(&self, mut event: TextEvent, generation: u64) {
        match &mut event {
            TextEvent::Key(s) => s.generation = generation,
            TextEvent::Click { generation: g } => *g = generation,
        }
        if let Some(tx) = &self.text {
            let _ = tx.send(event);
        }
    }

    /// A key went down or up. Auto-repeat (repeated downs without an up) counts once.
    /// Returns a counted press, or `None` for a release or a repeat.
    pub fn key(&self, down: bool, scan: u16, extended: bool, vk: u16) -> Option<Counted> {
        let slot = if scan != 0 && scan <= 0xFF {
            scan as usize | if extended { 0x100 } else { 0 }
        } else {
            0x200 | (vk as usize & 0xFF)
        };
        let index = keyboard::lookup(scan, extended, vk);
        if down {
            if self.down[slot].swap(true, Relaxed) {
                return None; // auto-repeat
            }
            self.shared.counters.key(index);
            if let Some(i) = index {
                self.shared.press(i);
            }
            Some(Counted { key: index })
        } else {
            self.down[slot].store(false, Relaxed);
            if let Some(i) = index {
                self.shared.release(i);
            }
            None
        }
    }

    /// Whether counted presses should be attributed to the foreground app.
    pub fn tracks_apps(&self) -> bool {
        self.shared.track_apps.load(Relaxed)
    }

    /// A counted press landed in `window` (the foreground window handle; 0 for none).
    pub fn typed_in(&self, window: usize, press: Counted) {
        if window != 0 && self.tracks_apps() {
            self.shared.windows.add(window, press.key);
        }
    }

    /// Whether shortcuts should be counted.
    pub fn tracks_shortcuts(&self) -> bool {
        self.shared.track_shortcuts.load(Relaxed)
    }

    /// Notes a counted press of virtual key `vk` if it may be a shortcut. `held` reads the
    /// modifiers from the OS: key events alone would leave one stuck when its release is missed.
    /// `place` gives the foreground window and its keyboard layout, and is only asked for
    /// presses worth noting.
    pub fn shortcut(&self, press: Counted, vk: u16, held: impl FnOnce() -> Mods, place: impl FnOnce() -> (usize, usize)) {
        let Some(key) = press.key.filter(|_| self.tracks_shortcuts()) else { return };
        let mods = held();
        if shortcuts::is_candidate(key, mods) {
            let (window, layout) = place();
            self.shared.shortcuts.add(Press { key, vk, mods, window, layout });
        }
    }

    /// A mouse button went down or up with the pointer at `(x, y)`.
    pub fn button(&self, button: MouseButton, down: bool, x: i32, y: i32) {
        let glow = glow_for_button(button);
        if down {
            self.heat(Event::Click { x, y });
            if let Some(generation) = self.text_generation() {
                self.text(TextEvent::Click { generation }, generation);
            }
            self.shared.counters.button(button);
            self.shared.press(glow);
        } else {
            self.shared.release(glow);
        }
    }

    /// Wheel movement in delta units (120 per notch; touchpads send fractions of that).
    pub fn wheel(&self, delta: i32, horizontal: bool) {
        let rest = &self.wheel_rest[horizontal as usize];
        let total = rest.load(Relaxed).saturating_add(delta);
        let notches = total / WHEEL_DELTA;
        rest.store(total - notches * WHEEL_DELTA, Relaxed);
        if notches != 0 {
            self.shared.counters.wheel(notches.unsigned_abs() as u64, horizontal);
            self.shared.flash(GLOW_WHEEL);
        }
    }

    /// The pointer moved to `(x, y)` in screen pixels at `time_ms` (the hook's millisecond
    /// clock, which wraps). The time since the previous move is how long it rested there.
    pub fn moved(&self, x: i32, y: i32, time_ms: u32) {
        let packed = ((x as u32 as u64) << 32) | y as u32 as u64;
        let prev = self.last_pos.swap(packed, Relaxed);
        let prev_ms = self.last_move_ms.swap(time_ms, Relaxed);
        if !self.has_pos.swap(true, Relaxed) {
            return;
        }
        let (px, py) = ((prev >> 32) as u32 as i32, prev as u32 as i32);
        let rested = time_ms.wrapping_sub(prev_ms).min(LINGER_CAP_MS);
        if rested > 0 {
            self.heat(Event::Dwell { x: px, y: py, ms: rested });
        }
        let step = f64::hypot((x - px) as f64, (y - py) as f64);
        if step > MAX_STEP_PX {
            return;
        }
        let travelled = f64::from_bits(self.travel_rest.load(Relaxed)) + step;
        let whole = travelled.floor();
        self.travel_rest.store((travelled - whole).to_bits(), Relaxed);
        if whole >= 1.0 {
            self.shared.counters.distance(whole as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Input {
        Input::new(Arc::new(Shared::default()))
    }

    #[test]
    fn auto_repeat_counts_once() {
        let input = input();
        for _ in 0..5 {
            input.key(true, 0x1E, false, 0x41);
        }
        input.key(false, 0x1E, false, 0x41);
        input.key(true, 0x1E, false, 0x41);
        let tally = input.shared.counters.snapshot();
        assert_eq!(tally.keys_total, 2);
        assert_eq!(tally.keys["KeyA"], 2);
    }

    #[test]
    fn twin_keys_track_state_separately() {
        let input = input();
        input.key(true, 0x1C, false, 0x0D); // Enter held…
        input.key(true, 0x1C, true, 0x0D); // …NumpadEnter still counts.
        assert_eq!(input.shared.counters.keys_total(), 2);
    }

    #[test]
    fn app_attribution_only_while_tracking() {
        let input = input();
        let a = input.key(true, 0x1E, false, 0x41).expect("a counted press");
        assert_eq!(a.key, keyboard::index_of("KeyA"));
        assert_eq!(input.key(true, 0x1E, false, 0x41), None); // auto-repeat
        assert_eq!(input.key(false, 0x1E, false, 0x41), None);
        input.typed_in(7, a);
        assert!(input.shared.windows.drain().is_empty());

        input.shared.track_apps.store(true, Relaxed);
        let other = Counted { key: None };
        input.typed_in(7, a);
        input.typed_in(7, a);
        input.typed_in(7, other);
        input.typed_in(9, a);
        input.typed_in(0, a); // no foreground window
        let counts = input.shared.windows.drain();
        assert_eq!((counts[&(7, a.key)], counts[&(7, None)], counts[&(9, a.key)], counts.len()), (2, 1, 1, 3));
    }

    const CTRL: Mods = Mods { win: false, ctrl: true, alt: false, shift: false, right_alt: false };

    /// Presses a key the way the hook does, with `held` as the OS's modifiers.
    fn hook(input: &Input, scan: u16, vk: u16, held: Mods) {
        if let Some(press) = input.key(true, scan, false, vk) {
            input.shortcut(press, vk, || held, || (7, 0));
        }
    }

    #[test]
    fn shortcuts_are_noted_only_while_counting_them() {
        let input = input();
        hook(&input, 0x2E, 0x43, CTRL);
        assert!(input.shared.shortcuts.drain().is_empty(), "off by default");
        input.key(false, 0x2E, false, 0x43);

        input.shared.track_shortcuts.store(true, Relaxed);
        hook(&input, 0x2E, 0x43, CTRL);
        hook(&input, 0x2E, 0x43, CTRL); // auto-repeat
        let noted = input.shared.shortcuts.drain();
        let c = Press { key: keyboard::index_of("KeyC").unwrap(), vk: 0x43, mods: CTRL, window: 7, layout: 0 };
        assert_eq!(noted, [(c, 1)].into());
    }

    #[test]
    fn a_missed_key_up_never_turns_typing_into_shortcuts() {
        let input = input();
        input.shared.track_shortcuts.store(true, Relaxed);
        // Win+L locks the screen: neither key's release reaches the hook. The same for Ctrl and
        // Alt at a UAC prompt.
        input.key(true, 0x5B, true, 0x5B);
        input.key(true, 0x1D, false, 0xA2);
        input.key(true, 0x38, false, 0xA4);
        // Back at the desktop, the OS says nothing is held, or just Shift.
        for (scan, vk) in [(0x23, 0x48), (0x12, 0x45), (0x26, 0x4C), (0x18, 0x4F)] {
            hook(&input, scan, vk, Mods::default());
            input.key(false, scan, false, vk);
            hook(&input, scan, vk, Mods { shift: true, ..Mods::default() });
            input.key(false, scan, false, vk);
        }
        assert!(input.shared.shortcuts.drain().is_empty());
    }

    #[test]
    fn touchpad_wheel_fractions_add_up() {
        let input = input();
        for _ in 0..6 {
            input.wheel(40, false);
        }
        input.wheel(-360, false);
        let tally = input.shared.counters.snapshot();
        assert_eq!(tally.mouse.wheel, 2 + 3);
    }

    #[test]
    fn clicks_reach_the_words_thread_only_while_tracking() {
        let (tx, rx) = std::sync::mpsc::channel();
        let input = Input::new(Arc::new(Shared::default())).with_text(tx);
        input.button(MouseButton::Left, true, 0, 0);
        assert!(rx.try_recv().is_err());
        input.shared.advanced.store(true, Relaxed);
        input.button(MouseButton::Left, true, 0, 0);
        assert_eq!(rx.try_recv(), Ok(TextEvent::Click { generation: 0 }));
        input.shared.advanced_toggles.store(7, Relaxed);
        input.button(MouseButton::Left, true, 0, 0);
        assert_eq!(rx.try_recv(), Ok(TextEvent::Click { generation: 7 }), "stamped when captured");
    }

    #[test]
    fn travel_keeps_fractions_and_skips_warps() {
        let input = input();
        input.moved(0, 0, 0);
        for i in 1..=10 {
            input.moved(i, i, 0); // ten steps of √2
        }
        input.moved(9000, 9000, 0);
        assert_eq!(input.shared.counters.snapshot().mouse.distance_px, 14);
    }

    #[test]
    fn rests_and_clicks_feed_the_heatmap() {
        let (tx, rx) = std::sync::mpsc::channel();
        let input = input().with_heat(tx);
        input.moved(10, 20, u32::MAX - 99); // the first position has no rest yet
        input.moved(30, 40, 400); // 500 ms at (10, 20), across the clock wrapping
        input.moved(31, 40, 400); // no time passed: nothing to report
        input.button(MouseButton::Left, true, 31, 40);
        input.button(MouseButton::Left, false, 31, 40);
        input.moved(0, 0, 400 + 3_600_000); // an hour away counts as the cap
        let events: Vec<Event> = rx.try_iter().collect();
        assert_eq!(
            events,
            [
                Event::Dwell { x: 10, y: 20, ms: 500 },
                Event::Click { x: 31, y: 40 },
                Event::Dwell { x: 31, y: 40, ms: LINGER_CAP_MS },
            ]
        );
    }
}
