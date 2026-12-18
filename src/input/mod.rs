//! Global input capture. The platform module installs OS hooks and forwards raw events to
//! [`Input`], which turns them into counts and glows.
//!
//! Only counts leave this module: no characters, no key order, no timing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::Relaxed};

use crate::keyboard::{self, GLOW_WHEEL, MouseButton, glow_for_button};
use crate::stats::Shared;

#[cfg(windows)]
mod windows;

/// Starts capturing keyboard and mouse input system-wide.
pub fn start(shared: Arc<Shared>) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::start(Input::new(shared))
    }
    #[cfg(not(windows))]
    {
        let _ = shared;
        Err("Global input capture is only implemented on Windows so far.".into())
    }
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
    has_pos: AtomicBool,
    travel_rest: AtomicU64,
}

impl Input {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            down: (0..KEY_SLOTS).map(|_| AtomicBool::new(false)).collect(),
            wheel_rest: Default::default(),
            last_pos: AtomicU64::new(0),
            has_pos: AtomicBool::new(false),
            travel_rest: AtomicU64::new(0f64.to_bits()),
        }
    }

    /// A key went down or up. Auto-repeat (repeated downs without an up) counts once.
    pub fn key(&self, down: bool, scan: u16, extended: bool, vk: u16) {
        let slot = if scan != 0 && scan <= 0xFF {
            scan as usize | if extended { 0x100 } else { 0 }
        } else {
            0x200 | (vk as usize & 0xFF)
        };
        let index = keyboard::lookup(scan, extended, vk);
        if down {
            if self.down[slot].swap(true, Relaxed) {
                return; // auto-repeat
            }
            self.shared.counters.key(index);
            if let Some(i) = index {
                self.shared.press(i);
            }
        } else {
            self.down[slot].store(false, Relaxed);
            if let Some(i) = index {
                self.shared.release(i);
            }
        }
    }

    pub fn button(&self, button: MouseButton, down: bool) {
        let glow = glow_for_button(button);
        if down {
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

    /// The pointer moved to `(x, y)` in screen pixels.
    pub fn moved(&self, x: i32, y: i32) {
        let packed = ((x as u32 as u64) << 32) | y as u32 as u64;
        let prev = self.last_pos.swap(packed, Relaxed);
        if !self.has_pos.swap(true, Relaxed) {
            return;
        }
        let (px, py) = ((prev >> 32) as u32 as i32, prev as u32 as i32);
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
    fn travel_keeps_fractions_and_skips_warps() {
        let input = input();
        input.moved(0, 0);
        for i in 1..=10 {
            input.moved(i, i); // ten steps of √2
        }
        input.moved(9000, 9000);
        assert_eq!(input.shared.counters.snapshot().mouse.distance_px, 14);
    }
}
