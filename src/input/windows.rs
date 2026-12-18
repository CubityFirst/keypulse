//! Windows low-level keyboard and mouse hooks (`WH_KEYBOARD_LL`, `WH_MOUSE_LL`).
//!
//! The hooks run on a dedicated thread with its own message loop. Windows silently removes a
//! low-level hook whose callback is slow, so the callbacks only bump atomics and return.
//! Injected events (from automation tools, remote-control software, `SendInput`) are ignored.
//! With Advanced Tracking on, key presses are also captured for [`super::text_windows`].

#![allow(unsafe_code)]

use std::ptr::null_mut;
use std::sync::OnceLock;
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{GetLastError, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use super::Input;
use crate::keyboard::MouseButton;

static INPUT: OnceLock<Input> = OnceLock::new();

const XBUTTON1: u16 = 1;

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
                let _ = ready_tx.send(Ok(()));
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                UnhookWindowsHookEx(keyboard);
                UnhookWindowsHookEx(mouse);
            }
        })
        .map_err(|e| format!("Couldn't start the input thread: {e}"))?;
    ready_rx.recv().map_err(|_| "The input thread exited during startup.".to_owned())?
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(input) = INPUT.get()
    {
        // SAFETY: for HC_ACTION, `lparam` points to a KBDLLHOOKSTRUCT owned by the system.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if info.flags & LLKHF_INJECTED == 0 {
            let extended = info.flags & LLKHF_EXTENDED != 0;
            let (scan, vk) = (info.scanCode as u16, info.vkCode as u16);
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    input.key(true, scan, extended, vk);
                    // Repeats too: holding Backspace deletes many characters.
                    if let Some(generation) = input.text_generation() {
                        input.text(super::text_windows::capture(info), generation);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => input.key(false, scan, extended, vk),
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
            match wparam as u32 {
                WM_MOUSEMOVE => input.moved(info.pt.x, info.pt.y),
                WM_LBUTTONDOWN => input.button(MouseButton::Left, true),
                WM_LBUTTONUP => input.button(MouseButton::Left, false),
                WM_RBUTTONDOWN => input.button(MouseButton::Right, true),
                WM_RBUTTONUP => input.button(MouseButton::Right, false),
                WM_MBUTTONDOWN => input.button(MouseButton::Middle, true),
                WM_MBUTTONUP => input.button(MouseButton::Middle, false),
                WM_XBUTTONDOWN => input.button(x_button(), true),
                WM_XBUTTONUP => input.button(x_button(), false),
                WM_MOUSEWHEEL => input.wheel(high as i16 as i32, false),
                WM_MOUSEHWHEEL => input.wheel(high as i16 as i32, true),
                _ => {}
            }
        }
    }
    // SAFETY: forwarding the unmodified hook arguments, as every hook procedure must.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}
