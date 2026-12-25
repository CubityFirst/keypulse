//! Windows low-level keyboard and mouse hooks (`WH_KEYBOARD_LL`, `WH_MOUSE_LL`).
//!
//! The hooks run on a dedicated thread with its own message loop. Windows silently removes a
//! low-level hook whose callback is slow, so the callbacks only bump atomics and return.
//! Injected events (from automation tools, remote-control software, `SendInput`) are ignored, and so
//! are the extra presses Windows makes up around AltGr and Shift+numpad.
//! With Advanced Tracking on, key presses are also captured for [`super::text_windows`].
//! With app tracking on, a counted press also reads the foreground window handle (a cheap
//! user32 call) and notes it with the key; resolving it to an app name happens later on the
//! sync thread.
//! With shortcut counting on, a counted press also reads which modifiers are held, and, only when
//! Ctrl, Alt or Win is, the foreground window and its keyboard layout.

#![allow(unsafe_code)]

use std::ptr::null_mut;
use std::sync::OnceLock;
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, EVENT_SYSTEM_DESKTOPSWITCH, EnumChildWindows, GA_ROOT, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    WINEVENT_OUTOFCONTEXT,
};

use super::Input;
use super::text_windows::app_name as process_name;
use crate::heatmap::Monitor;
use crate::keyboard::MouseButton;

static INPUT: OnceLock<Input> = OnceLock::new();

const XBUTTON1: u16 = 1;
/// `MONITORINFOF_PRIMARY`.
const PRIMARY: u32 = 1;

/// Set in the scan codes of key events Windows makes up: the left Ctrl before AltGr (0x21D), and
/// Shift let go and pressed again around a numpad key (0x22A, 0x236). They aren't flagged as injected.
const MADE_UP: u32 = 0x200;

/// Whether a person pressed or released the key.
fn is_typed(info: &KBDLLHOOKSTRUCT) -> bool {
    info.flags & LLKHF_INJECTED == 0 && info.scanCode & MADE_UP == 0
}

pub fn start(input: Input) -> Result<(), String> {
    INPUT.set(input).map_err(|_| "Input capture already started.".to_owned())?;
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("keypulse-input".into())
        .spawn(move || {
            // SAFETY: plain Win32 calls on this thread; the hook procedures are `extern "system"`
            // functions with the signatures `SetWindowsHookExW` expects, and `msg` outlives the loop.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let module = GetModuleHandleW(std::ptr::null());
                let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
                if keyboard.is_null() || mouse.is_null() {
                    let code = GetLastError();
                    if !keyboard.is_null() {
                        UnhookWindowsHookEx(keyboard);
                    }
                    if !mouse.is_null() {
                        UnhookWindowsHookEx(mouse);
                    }
                    let _ = ready_tx.send(Err(format!("Couldn't install input hooks (error {code}).")));
                    return;
                }
                // Called on this thread, by the message loop below.
                let desktop = SetWinEventHook(EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH, null_mut(), Some(desktop_switched), 0, 0, WINEVENT_OUTOFCONTEXT);
                let _ = ready_tx.send(Ok(()));
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if !desktop.is_null() {
                    UnhookWinEvent(desktop);
                }
                UnhookWindowsHookEx(keyboard);
                UnhookWindowsHookEx(mouse);
            }
        })
        .map_err(|e| format!("Couldn't start the input thread: {e}"))?;
    ready_rx.recv().map_err(|_| "The input thread exited during startup.".to_owned())?
}

/// Windows switched to or from the lock screen or a UAC prompt, where the hooks see nothing.
unsafe extern "system" fn desktop_switched(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if let Some(input) = INPUT.get() {
        input.forget_held();
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(input) = INPUT.get()
    {
        // SAFETY: for HC_ACTION, `lparam` points to a KBDLLHOOKSTRUCT owned by the system.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if is_typed(info) {
            let extended = info.flags & LLKHF_EXTENDED != 0;
            let (scan, vk) = (info.scanCode as u16, info.vkCode as u16);
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let counted = input.key(true, scan, extended, vk);
                    if let Some(press) = counted
                        && input.tracks_apps()
                    {
                        // SAFETY: no arguments; returns null when no window has focus.
                        input.typed_in(unsafe { GetForegroundWindow() } as usize, press);
                    }
                    if let Some(press) = counted
                        && input.tracks_shortcuts()
                    {
                        input.shortcut(press, vk, super::text_windows::held_modifiers, super::text_windows::foreground);
                    }
                    // Repeats too: holding Backspace deletes many characters.
                    if let Some(generation) = input.text_generation() {
                        input.text(super::text_windows::capture(info, counted.is_none()), generation);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    input.key(false, scan, extended, vk);
                }
                _ => {}
            }
        }
    }
    // SAFETY: forwarding the unmodified hook arguments, as every hook procedure must.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(input) = INPUT.get()
    {
        // SAFETY: for HC_ACTION, `lparam` points to an MSLLHOOKSTRUCT owned by the system.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if info.flags & LLMHF_INJECTED == 0 {
            let high = (info.mouseData >> 16) as u16;
            let x_button = || if high == XBUTTON1 { MouseButton::Back } else { MouseButton::Forward };
            // Low-level hooks always report per-monitor-aware physical coordinates.
            let (x, y) = (info.pt.x, info.pt.y);
            match wparam as u32 {
                WM_MOUSEMOVE => input.moved(x, y, info.time),
                WM_LBUTTONDOWN => input.button(MouseButton::Left, true, x, y),
                WM_LBUTTONUP => input.button(MouseButton::Left, false, x, y),
                WM_RBUTTONDOWN => input.button(MouseButton::Right, true, x, y),
                WM_RBUTTONUP => input.button(MouseButton::Right, false, x, y),
                WM_MBUTTONDOWN => input.button(MouseButton::Middle, true, x, y),
                WM_MBUTTONUP => input.button(MouseButton::Middle, false, x, y),
                WM_XBUTTONDOWN => input.button(x_button(), true, x, y),
                WM_XBUTTONUP => input.button(x_button(), false, x, y),
                WM_MOUSEWHEEL => input.wheel(high as i16 as i32, false),
                WM_MOUSEHWHEEL => input.wheel(high as i16 as i32, true),
                _ => {}
            }
        }
    }
    // SAFETY: forwarding the unmodified hook arguments, as every hook procedure must.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Store (UWP) apps run inside a frame owned by this process; the app is a child window.
const FRAME_HOST: &str = "applicationframehost.exe";

/// The executable name (lower case, e.g. `code.exe`) of the app that owns `window`, a window
/// handle from [`Input::typed_in`]. Store apps report the app itself, not their frame host.
pub fn window_app(window: usize) -> Option<String> {
    let hwnd = window as HWND;
    let pid = window_pid(hwnd)?;
    let name = process_name(pid)?;
    if name == FRAME_HOST
        && let Some(inner) = hosted_app(hwnd, pid).and_then(process_name)
    {
        return Some(inner);
    }
    Some(name)
}

/// The app a [`super::Stroke`] was typed in, from its foreground process and focused control. A Store app's foreground
/// process is its frame's, so its name comes from the control, or the window that's in.
pub fn typed_app(pid: u32, focus: usize) -> Option<String> {
    let name = process_name(pid)?;
    if name != FRAME_HOST {
        return Some(name);
    }
    // SAFETY: a stale or null handle just yields null.
    let root = unsafe { GetAncestor(focus as HWND, GA_ROOT) } as usize;
    [focus, root].into_iter().filter_map(window_app).find(|app| app != FRAME_HOST).or(Some(name))
}

fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer; a stale or null handle just yields 0.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid != 0).then_some(pid)
}

/// The first child window of a frame-host window that belongs to another process.
fn hosted_app(frame: HWND, frame_pid: u32) -> Option<u32> {
    struct Search {
        frame_pid: u32,
        found: u32,
    }
    unsafe extern "system" fn visit(child: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed to EnumChildWindows below, which
        // outlives the enumeration.
        let search = unsafe { &mut *(lparam as *mut Search) };
        match window_pid(child) {
            Some(pid) if pid != search.frame_pid => {
                search.found = pid;
                0 // stop
            }
            _ => 1,
        }
    }
    let mut search = Search { frame_pid, found: 0 };
    // SAFETY: `visit` matches WNDENUMPROC and only runs during this call.
    unsafe { EnumChildWindows(frame, Some(visit), &mut search as *mut Search as LPARAM) };
    (search.found != 0).then_some(search.found)
}

/// The connected displays, in the same physical pixels the mouse hook reports.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `data` is the `&mut Vec<Monitor>` passed to `EnumDisplayMonitors` below, which
        // calls this synchronously while that borrow is live.
        let out = unsafe { &mut *(data as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW with `cbSize` set, which GetMonitorInfoW accepts
        // through a MONITORINFO pointer.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) } != 0 {
            let r = info.monitorInfo.rcMonitor;
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            out.push(Monitor {
                device: String::from_utf16_lossy(&info.szDevice[..len]),
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                primary: info.monitorInfo.dwFlags & PRIMARY != 0,
            });
        }
        1
    }
    let mut out = Vec::new();
    // SAFETY: plain Win32 calls; the callback only runs during EnumDisplayMonitors, while
    // `out` is borrowed. The thread's DPI awareness is restored afterwards.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        EnumDisplayMonitors(null_mut(), std::ptr::null(), Some(each), (&raw mut out) as LPARAM);
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_windows_makes_up_arent_typed() {
        let event = |scan, flags| KBDLLHOOKSTRUCT { vkCode: 0xA2, scanCode: scan, flags, time: 0, dwExtraInfo: 0 };
        assert!(is_typed(&event(0x1D, 0)) && is_typed(&event(0x38, LLKHF_EXTENDED)), "left Ctrl, and AltGr itself");
        assert!(!is_typed(&event(0x1D, LLKHF_INJECTED)));
        for made_up in [0x21D, 0x22A, 0x236] {
            assert!(!is_typed(&event(made_up, 0)));
        }
    }

    #[test]
    fn names_this_process_and_ignores_dead_windows() {
        let name = process_name(std::process::id()).unwrap();
        assert!(name.starts_with("keypulse") && name.ends_with(".exe"), "{name}");
        assert_eq!(window_app(0), None);
        assert_eq!(typed_app(std::process::id(), 0), Some(name), "only a Store app's frame needs the focused control");
    }
}
