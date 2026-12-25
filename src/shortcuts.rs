//! Shortcut counting: which key combinations are pressed most, such as Ctrl+C, Alt+Tab and
//! Win+Shift+S. Off unless turned on, and kept on this computer ([`crate::history`]).
//!
//! Only combinations that don't type anything count, so nothing here hints at what was written:
//!
//! - Ctrl, Alt or Win has to be held. Shift plus a key is ordinary typing.
//! - AltGr (which Windows reports as Ctrl plus the right Alt) types characters, and so can Ctrl+Alt.
//!   Those are left out when the keyboard layout says they type something.
//! - Alt plus the numpad types a character by its number.
//!
//! The hook asks the OS which modifiers are held at each press instead of remembering them from
//! key events: a key-up can be missed (Win+L, a UAC prompt), and a modifier remembered as held
//! would turn everything typed next into "shortcuts".
//!
//! The hook only notes presses ([`Pressed`]). The sync thread works out which ones typed
//! something or were in an excluded app ([`crate::exclude`]), and counts the rest ([`count`]).

use std::collections::HashMap;
use std::sync::Mutex;

use crate::history::ShortcutCounts;
use crate::input;
use crate::keyboard::{self, KEYS, Layout};

/// The modifiers the OS says are held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub win: bool,
    pub ctrl: bool,
    /// Either Alt.
    pub alt: bool,
    pub shift: bool,
    /// The right Alt, which is AltGr on many layouts. `alt` is set too.
    pub right_alt: bool,
}

/// A press that may be a shortcut, as the hook notes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Press {
    /// Index into [`KEYS`].
    pub key: usize,
    pub vk: u16,
    pub mods: Mods,
    /// The foreground window and its keyboard layout (`HKL`); 0 when unknown.
    pub window: usize,
    pub layout: usize,
}

/// Whether pressing `key` with `mods` held can be a shortcut, as far as the keys alone tell.
/// [`count`] also drops the ones that type a character on the layout in use.
pub fn is_candidate(key: usize, mods: Mods) -> bool {
    let code = KEYS[key].code;
    if !(mods.ctrl || mods.alt || mods.win) || is_modifier(code) {
        return false;
    }
    if mods.ctrl && mods.right_alt {
        return false; // AltGr.
    }
    // Alt+0233 types é. (With the Num Lock off too, when these are arrows and so on.)
    let alt_code = code == "NumpadAdd" || code == "NumpadDecimal" || code.strip_prefix("Numpad").is_some_and(|n| n.parse::<u8>().is_ok());
    !(alt_code && mods.alt && !mods.ctrl && !mods.win)
}

fn is_modifier(code: &str) -> bool {
    matches!(code, "ShiftLeft" | "ShiftRight" | "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight")
}

/// Whether what a layout says a press types, `typed`, makes it typing instead of a shortcut.
/// Ctrl with a letter "types" a control character, and Ctrl+Space a space; neither is text.
pub fn is_text(typed: &str, mods: Mods) -> bool {
    let ctrl_space = typed == " " && !mods.alt;
    !ctrl_space && typed.chars().any(|c| !c.is_control())
}

/// Presses noted by the hook until the sync thread drains them. Like
/// [`crate::stats::WindowCounts`], each side holds the lock only for a moment.
#[derive(Default)]
pub struct Pressed(Mutex<HashMap<Press, u64>>);

impl Pressed {
    pub fn add(&self, press: Press) {
        if let Ok(mut map) = self.0.lock() {
            *map.entry(press).or_default() += 1;
        }
    }

    pub fn drain(&self) -> HashMap<Press, u64> {
        self.0.lock().map(|mut map| std::mem::take(&mut *map)).unwrap_or_default()
    }
}

/// Turns noted presses into counts per shortcut, leaving out those that typed a character
/// (`types`) and those in `excluded` apps (`app` names a window's program).
pub fn count(pressed: HashMap<Press, u64>, types: impl Fn(&Press) -> bool, app: impl Fn(usize) -> Option<String>, excluded: impl Fn(&str) -> bool) -> ShortcutCounts {
    let mut left_out = HashMap::new();
    let mut counts = ShortcutCounts::new();
    for (press, n) in pressed {
        let left_out = *left_out.entry(press.window).or_insert_with(|| excluded(app(press.window).as_deref().unwrap_or(input::UNKNOWN_APP)));
        if !left_out && !types(&press) {
            *counts.entry(id(press.key, press.mods)).or_default() += n;
        }
    }
    counts
}

/// How a shortcut is saved: its modifiers in a fixed order, then the key's
/// `KeyboardEvent.code`, such as `Win+Shift+KeyS`. By position, like every other count, so
/// changing how the keyboard is labelled never changes the counts.
fn id(key: usize, mods: Mods) -> String {
    let mut id = String::new();
    for (on, name) in [(mods.win, "Win+"), (mods.ctrl, "Ctrl+"), (mods.alt, "Alt+"), (mods.shift, "Shift+")] {
        if on {
            id.push_str(name);
        }
    }
    id + KEYS[key].code
}

/// The keys of a saved shortcut as `layout` labels them: `Win`, `Shift`, `S`.
pub fn key_names(id: &str, layout: Layout) -> Vec<String> {
    id.split('+').map(|part| keyboard::index_of(part).map_or_else(|| part.to_owned(), |key| keyboard::key_name(layout, key))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard::{Legend, Shape, index_of};

    const NONE: Mods = Mods { win: false, ctrl: false, alt: false, shift: false, right_alt: false };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const WIN: Mods = Mods { win: true, ..NONE };
    const SHIFT: Mods = Mods { shift: true, ..NONE };

    fn candidate(code: &str, mods: Mods) -> bool {
        is_candidate(index_of(code).unwrap(), mods)
    }

    #[test]
    fn typing_is_never_a_shortcut() {
        assert!(candidate("KeyC", CTRL));
        assert!(candidate("Tab", ALT));
        assert!(candidate("KeyS", Mods { shift: true, ..WIN }));
        assert!(candidate("Delete", Mods { alt: true, ..CTRL }));
        for code in ["KeyA", "Digit1", "Enter", "ArrowLeft", "F5"] {
            assert!(!candidate(code, NONE) && !candidate(code, SHIFT), "{code} alone or with Shift");
        }
        for mods in [Mods { right_alt: true, alt: true, ..CTRL }, Mods { right_alt: true, alt: true, shift: true, ..CTRL }] {
            assert!(!candidate("KeyE", mods), "AltGr types €");
        }
        // Alt codes: with Ctrl or Win held as well, the numpad types nothing.
        assert!(!candidate("Numpad0", ALT) && !candidate("Numpad9", Mods { shift: true, ..ALT }) && !candidate("NumpadAdd", ALT));
        assert!(candidate("Numpad0", CTRL) && candidate("NumpadEnter", ALT) && candidate("Digit1", ALT));
    }

    #[test]
    fn modifiers_on_their_own_are_not_shortcuts() {
        for code in ["ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"] {
            assert!(!candidate(code, Mods { win: true, ctrl: true, alt: true, shift: true, right_alt: false }), "{code}");
        }
    }

    #[test]
    fn what_the_layout_types_is_text() {
        let ctrl_alt = Mods { alt: true, ..CTRL };
        assert!(is_text("€", ctrl_alt), "Ctrl+Alt+E on a German layout");
        assert!(is_text("\u{a0}", ctrl_alt), "a no-break space");
        assert!(!is_text("", ctrl_alt), "Ctrl+Alt+T on a US layout");
        assert!(!is_text("\u{3}", CTRL), "Ctrl+C");
        assert!(!is_text(" ", CTRL), "Ctrl+Space");
        assert!(is_text("\u{200c}", Mods { shift: true, ..CTRL }), "Ctrl+Shift+2 on a Persian layout");
    }

    #[test]
    fn counts_leave_out_typed_characters_and_excluded_apps() {
        let press = |code: &str, mods, window| Press { key: index_of(code).unwrap(), vk: 0, mods, window, layout: 0 };
        let pressed = Pressed::default();
        for (p, n) in [
            (press("KeyC", CTRL, 1), 3),
            (press("KeyC", CTRL, 2), 2), // the same shortcut in another window
            (press("KeyC", CTRL, 3), 9), // in a password manager
            (press("KeyC", CTRL, 4), 7), // in an app excluded in Settings
            (press("KeyE", Mods { alt: true, ..CTRL }, 1), 4), // types €
            (press("KeyS", Mods { shift: true, ..WIN }, 0), 1), // no window in front
        ] {
            (0..n).for_each(|_| pressed.add(p));
        }
        let app = |window| match window {
            1 => Some("code.exe".to_owned()),
            3 => Some("bitwarden.exe".to_owned()),
            4 => Some("game.exe".to_owned()),
            _ => None,
        };
        let mut excluded = crate::exclude::ExcludedApps::default();
        excluded.set("game.exe", true);
        let counts = count(pressed.drain(), |p| p.mods.ctrl && p.mods.alt, app, |app| excluded.covers(app));
        assert_eq!(counts, [("Ctrl+KeyC".to_owned(), 5), ("Win+Shift+KeyS".to_owned(), 1)].into());
        assert!(pressed.drain().is_empty(), "drained once");
    }

    #[test]
    fn names_follow_the_keyboard_setting() {
        let names = |id: &str, legend, shape| key_names(id, Layout { legend, shape, ..Layout::default() }).join(" ");
        assert_eq!(names("Win+Shift+KeyS", Legend::Qwerty, Shape::Ansi), "Win Shift S");
        assert_eq!(names("Ctrl+KeyQ", Legend::Azerty, Shape::Ansi), "Ctrl A");
        assert_eq!(names("Ctrl+Backslash", Legend::Qwerty, Shape::Iso), "Ctrl #");
        assert_eq!(names("Ctrl+Space", Legend::Qwerty, Shape::Ansi), "Ctrl Space");
        assert_eq!(names("Ctrl+Numpad1", Legend::Azerty, Shape::Ansi), "Ctrl Num 1", "not the 1 over the letters");
        assert_eq!(names("Ctrl+F24", Legend::Qwerty, Shape::Ansi), "Ctrl F24", "saved by a later version");
        // Every modifier, in the order Windows writes them.
        let all = id(index_of("PageUp").unwrap(), Mods { win: true, ctrl: true, alt: true, shift: true, right_alt: false });
        assert_eq!(all, "Win+Ctrl+Alt+Shift+PageUp");
    }
}
