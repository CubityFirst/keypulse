//! Whether a borderless window, such as a full-screen game, hides all of keypulse's, so nothing is drawn
//! for no one ([`crate::sync`]). Rune sees to windows with a frame itself, but takes one without for a
//! floating one that may show what's under it, and draws every frame of every glow behind it.
//!
//! keypulse mustn't look frozen to someone who can see it, so whatever isn't certain counts as not hidden.

#![allow(unsafe_code)]

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMSBT_NONE, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::GetWindowRgnBox;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_MINIMIZE, WS_POPUP, WS_VISIBLE,
};

use crate::input;

/// Left, top, right and bottom, in physical pixels.
type Rect = [i32; 4];

/// What Windows says about the window in front.
#[derive(Clone, Copy, Debug)]
struct Front {
    style: u32,
    ex_style: u32,
    /// Whether it's cut to a shape, which may have holes.
    shaped: bool,
    /// Why Windows keeps it off the screen: 0 when it doesn't, `None` when it won't say.
    cloaked: Option<u32>,
    /// The kind of see-through background Windows draws in it. `None` before Windows 11, which has none.
    backdrop: Option<i32>,
}

impl Front {
    /// Whether it's a borderless window on screen that surely shows nothing of what's under it.
    fn opaque(&self) -> bool {
        // Without a redirection bitmap, a window is as see-through as what its app draws. Tool windows float over others.
        const MAY_SHOW: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
        self.style & (WS_POPUP | WS_VISIBLE | WS_MINIMIZE) == WS_POPUP | WS_VISIBLE
            && self.ex_style & MAY_SHOW == 0
            && !self.shaped
            && self.cloaked == Some(0)
            && self.backdrop.is_none_or(|kind| kind <= DWMSBT_NONE)
    }
}

/// Whether a window is on screen, as far as Windows says. Rune's own for events is `WS_VISIBLE`, but cloaked.
fn may_be_seen(style: u32, cloaked: Option<u32>) -> bool {
    style & (WS_VISIBLE | WS_MINIMIZE) == WS_VISIBLE && cloaked.is_none_or(|by| by == 0)
}

/// Whether a window at `front` lies over all that `displays` show of `windows`, which are behind it.
/// Not when they show nothing of them: then something's amiss.
fn hides(front: Rect, windows: &[Rect], displays: &[Rect]) -> bool {
    let mut shown = windows.iter().flat_map(|w| displays.iter().map(move |d| [w[0].max(d[0]), w[1].max(d[1]), w[2].min(d[2]), w[3].min(d[3])])).filter(|r| r[0] < r[2] && r[1] < r[3]).peekable();
    shown.peek().is_some() && shown.all(|r| front[0] <= r[0] && front[1] <= r[1] && front[2] >= r[2] && front[3] >= r[3])
}

/// Whether the window in front hides all of keypulse's. Takes about 3 µs, or 150 µs when that's a
/// borderless one, as it then has to go through all the windows there are.
pub fn covered() -> bool {
    // SAFETY: no arguments; returns null when no window has focus, as behind the lock screen.
    let front = unsafe { GetForegroundWindow() };
    if front.is_null() || is_ours(front) || !look(front).opaque() {
        return false;
    }
    let (Some(bounds), Some(windows)) = (bounds(front), windows_behind(front)) else { return false };
    let displays: Vec<Rect> = input::monitors().iter().map(|m| [m.x, m.y, m.x + m.w, m.y + m.h]).collect();
    hides(bounds, &windows, &displays)
}

fn is_ours(window: HWND) -> bool {
    let mut pid = 0;
    // SAFETY: `pid` is a valid out pointer; a stale handle leaves it 0.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid == std::process::id()
}

fn style(window: HWND) -> u32 {
    // SAFETY: a plain query; a stale handle has no style.
    unsafe { GetWindowLongW(window, GWL_STYLE) as u32 }
}

fn look(window: HWND) -> Front {
    let mut shape = RECT::default();
    let style = style(window);
    // SAFETY: plain queries, and `shape` is a valid out pointer; a stale handle fails them.
    let (ex_style, region) = unsafe { (GetWindowLongW(window, GWL_EXSTYLE) as u32, GetWindowRgnBox(window, &mut shape)) };
    // Few windows are borderless, so the slower questions are only asked about those.
    if style & WS_POPUP == 0 {
        return Front { style, ex_style, shaped: true, cloaked: None, backdrop: None };
    }
    Front { style, ex_style, shaped: region != 0, cloaked: attribute(window, DWMWA_CLOAKED), backdrop: attribute(window, DWMWA_SYSTEMBACKDROP_TYPE) }
}

/// Where a window is drawn, without the invisible borders it's resized by.
fn bounds(window: HWND) -> Option<Rect> {
    attribute(window, DWMWA_EXTENDED_FRAME_BOUNDS).map(|r: RECT| [r.left, r.top, r.right, r.bottom])
}

/// `T` is plain numbers of the size `which` is documented to have.
fn attribute<T: Default + Copy>(window: HWND, which: i32) -> Option<T> {
    let mut value = T::default();
    // SAFETY: `value` is a valid out pointer of the size given.
    let result = unsafe { DwmGetWindowAttribute(window, which as u32, (&raw mut value).cast(), size_of::<T>() as u32) };
    (result >= 0).then_some(value)
}

/// Where keypulse's windows on screen are. `None` if one isn't behind `front`: the window in front needn't be on
/// top, as when the focus follows the mouse or keypulse is kept above the others.
fn windows_behind(front: HWND) -> Option<Vec<Rect>> {
    struct Search {
        front: HWND,
        passed: bool,
        found: Option<Vec<Rect>>,
    }
    unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed to EnumWindows below, which outlives the enumeration.
        let search = unsafe { &mut *(lparam as *mut Search) };
        if window == search.front {
            search.passed = true;
        } else if is_ours(window) && may_be_seen(style(window), attribute(window, DWMWA_CLOAKED)) {
            let at = bounds(window).filter(|_| search.passed);
            search.found = search.found.take().zip(at).map(|(mut found, at)| {
                found.push(at);
                found
            });
        }
        search.found.is_some().into()
    }
    let mut search = Search { front, passed: false, found: Some(Vec::new()) };
    // SAFETY: `visit` matches WNDENUMPROC and only runs during this call. It goes from the top window down.
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    search.found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A borderless game, as an SDL one looks to Windows 11.
    const GAME: Front = Front { style: WS_POPUP | WS_VISIBLE, ex_style: 0, shaped: false, cloaked: Some(0), backdrop: Some(0) };
    const SCREEN: Rect = [0, 0, 2560, 1440];
    const KEYPULSE: Rect = [300, 200, 1400, 660];

    #[test]
    fn a_borderless_game_is_opaque() {
        assert!(GAME.opaque());
        assert!(Front { backdrop: Some(DWMSBT_NONE), ..GAME }.opaque());
        assert!(Front { backdrop: None, ..GAME }.opaque(), "Windows 10");
        assert!(Front { ex_style: 8, ..GAME }.opaque(), "kept on top, as full screen makes some");
    }

    #[test]
    fn anything_that_may_show_whats_under_it_isnt() {
        for ex_style in [WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_LAYERED | WS_EX_TOOLWINDOW | 8] {
            assert!(!Front { ex_style, ..GAME }.opaque(), "{ex_style:#x}");
        }
        for backdrop in [2, 3, 4, 5] {
            assert!(!Front { backdrop: Some(backdrop), ..GAME }.opaque(), "Mica, acrylic, tabbed and whatever comes next");
        }
        assert!(!Front { shaped: true, ..GAME }.opaque());
    }

    #[test]
    fn nor_is_a_window_that_isnt_there() {
        assert!(!Front { style: WS_POPUP, ..GAME }.opaque(), "hidden");
        assert!(!Front { style: WS_POPUP | WS_VISIBLE | WS_MINIMIZE, ..GAME }.opaque());
        for cloaked in [Some(1), Some(2), Some(4), None] {
            assert!(!Front { cloaked, ..GAME }.opaque(), "on another desktop, or Windows won't say");
        }
        assert!(!Front { style: WS_VISIBLE, ..GAME }.opaque(), "one with a frame is left to Rune");
        assert!(!look(std::ptr::null_mut()).opaque(), "closed meanwhile");
    }

    #[test]
    fn only_windows_of_ours_that_may_be_seen_count() {
        assert!(may_be_seen(WS_VISIBLE, Some(0)));
        assert!(may_be_seen(WS_VISIBLE, None), "Windows won't say");
        assert!(!may_be_seen(WS_VISIBLE | WS_POPUP, Some(1)), "Rune's own for events");
        assert!(!may_be_seen(WS_VISIBLE | WS_MINIMIZE, Some(0)) && !may_be_seen(0, Some(0)));
    }

    #[test]
    fn the_whole_window_has_to_be_hidden() {
        assert!(hides(SCREEN, &[KEYPULSE], &[SCREEN]));
        assert!(hides(KEYPULSE, &[KEYPULSE], &[SCREEN]), "just");
        for (edge, by) in [(0, 1), (1, 1), (2, -1), (3, -1)] {
            let mut short = KEYPULSE;
            short[edge] += by;
            assert!(!hides(short, &[KEYPULSE], &[SCREEN]), "a line of pixels shows");
        }
        assert!(!hides([1500, 0, 2560, 1440], &[KEYPULSE], &[SCREEN]), "beside it");
    }

    #[test]
    fn only_what_the_displays_show_counts() {
        // A 4K display at 200% left of and above the main one, so its coordinates are negative.
        let second = [-3840, -500, 0, 1660];
        let both = [SCREEN, second];
        assert!(hides(SCREEN, &[[2000, 1200, 3100, 1660]], &both), "the rest is past the edges");
        assert!(!hides(SCREEN, &[[-100, 200, 1000, 660]], &both), "the rest is on the other display");
        assert!(!hides(SCREEN, &[[-1500, 200, -400, 660]], &both), "all of it is");
        assert!(hides(second, &[[-1500, 200, -400, 660]], &both));
        assert!(hides([-3840, -500, 2560, 1660], &[[-100, 200, 1000, 660]], &both), "a game across both");
    }

    #[test]
    fn every_window_has_to_be_and_there_has_to_be_one() {
        let settings = [1300, 600, 1900, 1000];
        assert!(hides(SCREEN, &[KEYPULSE, settings], &[SCREEN]));
        assert!(!hides(KEYPULSE, &[KEYPULSE, settings], &[SCREEN]));
        assert!(!hides(SCREEN, &[], &[SCREEN]));
        assert!(!hides(SCREEN, &[KEYPULSE], &[]), "no displays");
        assert!(!hides(SCREEN, &[[4000, 0, 5000, 400]], &[SCREEN]), "keypulse is off the screen");
    }
}
