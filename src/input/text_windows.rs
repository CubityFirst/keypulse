//! Advanced Tracking on Windows: what the keyboard hook records about a key press, and reading
//! it back as text on the words thread. Also what shortcut counting needs from the OS: the
//! modifiers held, and whether a combination types a character.
//!
//! The hook only captures cheap facts (virtual key, modifiers, keyboard layout, foreground
//! process and focused control). The words thread turns them into characters with
//! `ToUnicodeEx`, passing flag 4 so the call leaves the system's dead-key state alone and
//! never disturbs what the app being typed into receives.

#![allow(unsafe_code)]

use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::Input::Ime::{IME_CMODE_NATIVE, ImmGetDefaultIMEWnd};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyboardLayout, ToUnicodeEx};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId,
    KBDLLHOOKSTRUCT, LLKHF_EXTENDED, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_IME_CONTROL,
};

use super::{Stroke, TextEvent};
use crate::keyboard::KEYS;
use crate::shortcuts::{self, Mods, Press};
use crate::words::Edit;

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_CAPITAL: u16 = 0x14;
const VK_ESCAPE: u16 = 0x1B;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_LSHIFT: u16 = 0xA0;
const VK_LCONTROL: u16 = 0xA2;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;
const VK_PROCESSKEY: u16 = 0xE5;
/// `ES_PASSWORD`: an edit control that shows bullets.
const ES_PASSWORD: i32 = 0x20;
/// `ToUnicodeEx` flag: don't change the keyboard state (Windows 10 1607 and later).
const NO_STATE_CHANGE: u32 = 0x4;
/// Questions for an IME's window (`WM_IME_CONTROL`), and how long to wait for each answer.
const IMC_GETCONVERSIONMODE: usize = 0x1;
const IMC_GETOPENSTATUS: usize = 0x5;
const IME_WAIT_MS: u32 = 50;

fn down(vk: u16) -> bool {
    // SAFETY: GetAsyncKeyState takes any virtual-key code and only reads input state.
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// The modifiers held right now, from the OS's own key state. Called on the hook thread.
pub fn held_modifiers() -> Mods {
    Mods { win: down(VK_LWIN) || down(VK_RWIN), ctrl: down(VK_CONTROL), alt: down(VK_MENU), shift: down(VK_SHIFT), right_alt: down(VK_RMENU) }
}

/// The foreground window and its keyboard layout. Called on the hook thread.
pub fn foreground() -> (usize, usize) {
    // SAFETY: plain Win32 queries; a null process-id pointer is allowed, and a null window
    // gives thread 0, whose layout is this thread's own.
    unsafe {
        let window = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(window, std::ptr::null_mut());
        (window as usize, GetKeyboardLayout(thread) as usize)
    }
}

/// Called on the hook thread for each key press, so it must stay quick: a handful of
/// non-blocking user32 calls. `repeat`: the key was already down (auto-repeat).
pub fn capture(info: &KBDLLHOOKSTRUCT, repeat: bool) -> TextEvent {
    // SAFETY: plain Win32 queries. `pid` and `gui` are live locals of the sizes the calls
    // expect, and `gui.cbSize` is set as GetGUIThreadInfo requires.
    let (pid, layout, focus) = unsafe {
        let foreground = GetForegroundWindow();
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(foreground, &mut pid);
        let layout = GetKeyboardLayout(thread) as usize;
        let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let focus = if thread != 0 && GetGUIThreadInfo(thread, &mut gui) != 0 && !gui.hwndFocus.is_null() {
            gui.hwndFocus
        } else {
            foreground
        };
        (pid, layout, focus as usize)
    };
    TextEvent::Key(Stroke {
        vk: info.vkCode as u16,
        scan: info.scanCode as u16,
        extended: info.flags & LLKHF_EXTENDED != 0,
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
        layout,
        pid,
        focus,
        time_ms: info.time,
        repeat,
        generation: 0,
    })
}

/// The characters a key press types on its keyboard layout, if any.
fn chars(s: &Stroke) -> Option<String> {
    // A dead key waits for the next one. Its accent is lost, the letter isn't.
    translate((s.vk, s.scan), (s.shift, s.ctrl, s.alt), s.layout).filter(|(_, dead)| !dead).map(|(typed, _)| typed)
}

/// Whether a possible shortcut types something on its layout, as AltGr and Ctrl+Alt often do.
pub fn types_text(p: &Press) -> bool {
    let m = p.mods;
    if !m.ctrl && !m.right_alt {
        return false; // Alt and Win alone never type; they'd translate as the bare key.
    }
    if p.layout == 0 {
        return m.alt; // Can't tell: leave it out if it could be typing.
    }
    // The right Alt without its Ctrl is still AltGr, if the layout has one.
    let ctrl_alt = (m.shift, true, m.alt);
    match translate((p.vk, KEYS[p.key].scan & 0xFF), ctrl_alt, p.layout) {
        Some((typed, dead)) => dead || shortcuts::is_text(&typed, m),
        None => false,
    }
}

/// What a key (virtual key, scan code) types with Shift, Ctrl and Alt held or not, and whether
/// it's a dead key. `None` when it types nothing.
fn translate((vk, scan): (u16, u16), (shift, ctrl, alt): (bool, bool, bool), layout: usize) -> Option<(String, bool)> {
    let mut state = [0u8; 256];
    for (on, keys) in [(shift, [VK_SHIFT, VK_LSHIFT]), (ctrl, [VK_CONTROL, VK_LCONTROL]), (alt, [VK_MENU, VK_LMENU])] {
        if on {
            keys.iter().for_each(|&k| state[k as usize] = 0x80);
        }
    }
    // Caps Lock is left off: it only changes case, and words are counted in lower case.
    let mut buf = [0u16; 8];
    // SAFETY: `state` is the 256-byte array ToUnicodeEx reads and `buf` holds `buf.len()`
    // UTF-16 units. NO_STATE_CHANGE keeps the call from touching shared keyboard state.
    let n = unsafe {
        ToUnicodeEx(vk as u32, scan as u32, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, NO_STATE_CHANGE, layout as _)
    };
    match n {
        0 => None,
        n if n < 0 => Some((String::new(), true)),
        n => Some((String::from_utf16_lossy(&buf[..buf.len().min(n as usize)]), false)),
    }
}

/// Reads a key press as an edit, given the characters it types (if any).
pub fn classify(s: &Stroke, chars: Option<String>) -> Option<Edit> {
    match s.vk {
        // Modifiers and lock keys on their own type nothing.
        0x10..=0x12 | 0xA0..=0xA5 | VK_LWIN | VK_RWIN | 0x5D | VK_CAPITAL | 0x90 | 0x91 => return None,
        // An IME took it ([`interpret`] finds the ones the hook reports as plain keys).
        VK_PROCESSKEY => return None,
        VK_BACK if s.ctrl && !s.alt => return Some(Edit::WordBack),
        VK_BACK => return Some(Edit::Back),
        VK_RETURN => return Some(Edit::End),
        // Tab, Esc, Page Up/Down, End, Home, arrows, Insert, Delete: the cursor moves.
        VK_TAB | VK_ESCAPE | 0x21..=0x28 | 0x2D | 0x2E => return Some(Edit::Break),
        _ => {}
    }
    // Shortcuts. Ctrl+Alt together is AltGr on many layouts, which types characters.
    if s.win || (s.ctrl != s.alt) {
        return Some(Edit::Break);
    }
    match chars {
        Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => Some(Edit::Text(text)),
        _ if s.ctrl && s.alt => Some(Edit::Break),
        _ => None,
    }
}

/// Reads a key press as an edit. What an IME turns into Chinese, Japanese or Korean isn't text we
/// can follow: the hook sees the keys of its reading (`nihao`), not what it types.
pub fn interpret(s: &Stroke) -> Option<Edit> {
    match classify(s, chars(s)) {
        Some(Edit::Text(_) | Edit::Back | Edit::WordBack) if uses_ime(s.layout) && is_composing(ime_mode(s.focus)) => Some(Edit::Break),
        edit => edit,
    }
}

/// Whether a keyboard layout's language (its low 10 bits) is Chinese, Japanese or Korean.
fn uses_ime(layout: usize) -> bool {
    matches!(layout & 0x3FF, 0x04 | 0x11 | 0x12)
}

/// Whether an IME answering this ([`ime_mode`]) turns keys into its own script. If it doesn't
/// answer, assume so.
fn is_composing(mode: Option<(bool, u32)>) -> bool {
    mode.is_none_or(|(open, conversion)| open && conversion & IME_CMODE_NATIVE != 0)
}

/// Whether the IME of the window `focus` is on, and its conversion mode, if it says. Waits for the
/// app being typed in, so never call it from the hook.
fn ime_mode(focus: usize) -> Option<(bool, u32)> {
    // SAFETY: a stale or null handle yields a null IME window.
    let ime = unsafe { ImmGetDefaultIMEWnd(focus as HWND) };
    let ask = |question: usize| {
        let mut answer = 0usize;
        // SAFETY: `answer` outlives the call, which gives up after IME_WAIT_MS.
        let answered = unsafe { SendMessageTimeoutW(ime, WM_IME_CONTROL, question, 0, SMTO_ABORTIFHUNG, IME_WAIT_MS, &mut answer) };
        (answered != 0).then_some(answer)
    };
    if ime.is_null() {
        return None;
    }
    Some((ask(IMC_GETOPENSTATUS)? != 0, ask(IMC_GETCONVERSIONMODE)? as u32))
}

/// The executable name of process `pid`, lower case (`notepad.exe`).
pub fn app_name(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked before use and closed afterwards; `buf` holds `len` units.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_lowercase)
    }
}

/// Whether `focus` is a classic Win32 password box (an edit control showing bullets).
/// Password fields inside browsers and most modern UI frameworks aren't windows of their own,
/// so they can't be detected this way.
pub fn is_password_field(focus: usize) -> bool {
    let hwnd = focus as HWND;
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: both calls tolerate stale handles (they fail and return 0); `class` holds
    // `class.len()` units.
    unsafe {
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]).to_ascii_lowercase();
        class.contains("edit") && GetWindowLongW(hwnd, GWL_STYLE) & ES_PASSWORD != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(vk: u16) -> Stroke {
        Stroke { vk, scan: 0, extended: false, shift: false, ctrl: false, alt: false, win: false, layout: 0, pid: 1, focus: 1, time_ms: 0, repeat: false, generation: 0 }
    }

    #[test]
    fn keys_become_edits() {
        let a = stroke(0x41);
        assert_eq!(classify(&a, Some("a".into())), Some(Edit::Text("a".into())));
        assert_eq!(classify(&stroke(VK_BACK), None), Some(Edit::Back));
        assert_eq!(classify(&Stroke { ctrl: true, ..stroke(VK_BACK) }, None), Some(Edit::WordBack));
        assert_eq!(classify(&stroke(VK_RETURN), Some("\r".into())), Some(Edit::End));
        assert_eq!(classify(&stroke(0x25), None), Some(Edit::Break), "left arrow");
        assert_eq!(classify(&stroke(VK_LSHIFT), None), None);
        assert_eq!(classify(&stroke(0x70), None), None, "F1 types nothing");
    }

    #[test]
    fn shortcuts_break_but_altgr_types() {
        assert_eq!(classify(&Stroke { ctrl: true, ..stroke(0x56) }, Some("\u{16}".into())), Some(Edit::Break), "Ctrl+V");
        assert_eq!(classify(&Stroke { alt: true, ..stroke(0x46) }, None), Some(Edit::Break), "Alt+F");
        assert_eq!(classify(&Stroke { win: true, ..stroke(0x44) }, Some("d".into())), Some(Edit::Break), "Win+D");
        let altgr = Stroke { ctrl: true, alt: true, ..stroke(0x45) };
        assert_eq!(classify(&altgr, Some("€".into())), Some(Edit::Text("€".into())));
        assert_eq!(classify(&altgr, None), Some(Edit::Break));
    }

    #[test]
    fn keys_an_ime_turns_into_its_own_script_arent_text() {
        let [us, uk, german] = [0x0409_0409, 0x0809_0809, 0x0407_0407];
        let [chinese, taiwanese, japanese, korean] = [0x0804_0804, 0x0404_0404, 0x0411_0411, 0x0412_0412];
        assert!([us, uk, german].iter().all(|&layout| !uses_ime(layout)));
        assert!([chinese, taiwanese, japanese, korean].iter().all(|&layout| uses_ime(layout)));
        assert!(is_composing(Some((true, 0x401))), "pinyin");
        assert!(!is_composing(Some((true, 0))), "switched to English with Shift");
        assert!(!is_composing(Some((false, 0x9))), "off");
        assert!(is_composing(None), "no answer");
        // Nothing has the focus, so nothing answers.
        assert_eq!(interpret(&Stroke { layout: japanese, focus: 0, ..stroke(VK_BACK) }), Some(Edit::Break));
        assert_eq!(interpret(&Stroke { layout: us, focus: 0, ..stroke(VK_BACK) }), Some(Edit::Back));
    }

    #[test]
    fn current_layout_translates() {
        // SAFETY: GetKeyboardLayout(0) only reads this thread's layout.
        let layout = unsafe { GetKeyboardLayout(0) } as usize;
        let key = |vk, scan, shift| Stroke { scan, shift, layout, ..stroke(vk) };
        assert_eq!(chars(&key(0x20, 0x39, false)).as_deref(), Some(" "));
        assert_eq!(chars(&key(0x70, 0x3B, false)), None, "F1 types nothing");
        // English layouts (US, UK, …) agree on these; other layouts may not.
        if layout & 0x3FF == 0x09 {
            assert_eq!(chars(&key(0x41, 0x1E, false)).as_deref(), Some("a"));
            assert_eq!(chars(&key(0x41, 0x1E, true)).as_deref(), Some("A"));
            assert_eq!(chars(&key(0x31, 0x02, true)).as_deref(), Some("!"));
        }
    }

    #[test]
    fn shortcuts_that_type_on_the_current_layout_are_found() {
        // SAFETY: GetKeyboardLayout(0) only reads this thread's layout.
        let layout = unsafe { GetKeyboardLayout(0) } as usize;
        let types = |code: &str, vk, mods, layout| types_text(&Press { key: crate::keyboard::index_of(code).unwrap(), vk, mods, window: 0, layout });
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let ctrl_alt = Mods { alt: true, ..ctrl };
        assert!(!types("KeyC", 0x43, ctrl, layout), "Ctrl+C");
        assert!(!types("KeyC", 0x43, Mods { shift: true, ..ctrl }, layout), "Ctrl+Shift+C");
        assert!(!types("Space", 0x20, ctrl, layout), "Ctrl+Space");
        assert!(!types("Backspace", 0x08, ctrl, layout), "Ctrl+Backspace");
        assert!(!types("Tab", 0x09, Mods { alt: true, ..Mods::default() }, layout), "Alt+Tab");
        assert!(!types("KeyD", 0x44, Mods { win: true, ..Mods::default() }, layout), "Win+D");
        assert!(!types("F5", 0x74, ctrl_alt, layout), "Ctrl+Alt+F5");
        assert!(types("KeyE", 0x45, ctrl_alt, 0), "an unknown layout may type with Ctrl+Alt");
        let right_alt = Mods { alt: true, right_alt: true, ..Mods::default() };
        match layout as u32 >> 16 {
            0x0409 => assert!(!types("KeyE", 0x45, ctrl_alt, layout) && !types("KeyE", 0x45, right_alt, layout), "US: types nothing"),
            // UK: Ctrl+Alt+4 is €.
            0x0809 => assert!(types("Digit4", 0x34, ctrl_alt, layout) && types("Digit4", 0x34, right_alt, layout)),
            _ => {}
        }
    }
}
