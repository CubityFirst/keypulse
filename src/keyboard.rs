//! The on-screen keyboard: every key it can draw, how OS key events map onto them, and the
//! layouts it can be drawn in (full-size, tenkeyless, 75%, 65% or 60%, ANSI or ISO, joined or split, and the
//! labels of a few common languages).
//!
//! Keys are identified by their *physical* position (PC set-1 scan code, `0xE0xx` for extended
//! keys) and named with web `KeyboardEvent.code` strings (`KeyA`, `NumpadEnter`, …). Counting by
//! position rather than by character keeps per-key totals meaningful on any keyboard layout,
//! which is what a heatmap wants, and means picking a layout only changes how the board is drawn.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// One key on the on-screen keyboard. Positions and sizes are in key units (1u = one letter key).
#[derive(Clone, Copy, Debug)]
pub struct KeyDef {
    /// Stable identifier sent to the Worker (`KeyboardEvent.code` naming).
    pub code: &'static str,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Set-1 scan code; extended keys carry the `0xE0` prefix in the high byte.
    pub scan: u16,
    /// Windows virtual-key code, used as a fallback when the scan code is missing or ambiguous.
    pub vk: u16,
}

const fn k(code: &'static str, label: &'static str, x: f32, y: f32, w: f32, scan: u16, vk: u16) -> KeyDef {
    KeyDef { code, label, x, y, w, h: 1.0, scan, vk }
}

const fn tall(code: &'static str, label: &'static str, x: f32, y: f32, scan: u16, vk: u16) -> KeyDef {
    KeyDef { code, label, x, y, w: 1.0, h: 2.0, scan, vk }
}

/// Full-size width and height in key units.
pub const WIDTH_U: f32 = 22.5;
pub const HEIGHT_U: f32 = 6.25;

// Row offsets: a quarter-unit gap separates the function row from the rest.
const R0: f32 = 0.0;
const R1: f32 = 1.25;
const R2: f32 = 2.25;
const R3: f32 = 3.25;
const R4: f32 = 4.25;
const R5: f32 = 5.25;

// Column offsets for the navigation cluster and the numpad.
const NAV: f32 = 15.25;
const NUM: f32 = 18.5;

/// Every key the board can draw, where it sits on a full-size ANSI board. `IntlBackslash` is
/// placed where ISO boards have it and drawn only on those; [`board`] moves the rest for ISO.
#[rustfmt::skip]
pub const KEYS: &[KeyDef] = &[
    // Function row.
    k("Escape", "Esc", 0.0, R0, 1.0, 0x01, 0x1B),
    k("F1", "F1", 2.0, R0, 1.0, 0x3B, 0x70),
    k("F2", "F2", 3.0, R0, 1.0, 0x3C, 0x71),
    k("F3", "F3", 4.0, R0, 1.0, 0x3D, 0x72),
    k("F4", "F4", 5.0, R0, 1.0, 0x3E, 0x73),
    k("F5", "F5", 6.5, R0, 1.0, 0x3F, 0x74),
    k("F6", "F6", 7.5, R0, 1.0, 0x40, 0x75),
    k("F7", "F7", 8.5, R0, 1.0, 0x41, 0x76),
    k("F8", "F8", 9.5, R0, 1.0, 0x42, 0x77),
    k("F9", "F9", 11.0, R0, 1.0, 0x43, 0x78),
    k("F10", "F10", 12.0, R0, 1.0, 0x44, 0x79),
    k("F11", "F11", 13.0, R0, 1.0, 0x57, 0x7A),
    k("F12", "F12", 14.0, R0, 1.0, 0x58, 0x7B),
    k("PrintScreen", "PrtSc", NAV, R0, 1.0, 0xE037, 0x2C),
    k("ScrollLock", "ScrLk", NAV + 1.0, R0, 1.0, 0x46, 0x91),
    k("Pause", "Pause", NAV + 2.0, R0, 1.0, 0xE11D, 0x13),
    // Number row.
    k("Backquote", "`", 0.0, R1, 1.0, 0x29, 0xC0),
    k("Digit1", "1", 1.0, R1, 1.0, 0x02, 0x31),
    k("Digit2", "2", 2.0, R1, 1.0, 0x03, 0x32),
    k("Digit3", "3", 3.0, R1, 1.0, 0x04, 0x33),
    k("Digit4", "4", 4.0, R1, 1.0, 0x05, 0x34),
    k("Digit5", "5", 5.0, R1, 1.0, 0x06, 0x35),
    k("Digit6", "6", 6.0, R1, 1.0, 0x07, 0x36),
    k("Digit7", "7", 7.0, R1, 1.0, 0x08, 0x37),
    k("Digit8", "8", 8.0, R1, 1.0, 0x09, 0x38),
    k("Digit9", "9", 9.0, R1, 1.0, 0x0A, 0x39),
    k("Digit0", "0", 10.0, R1, 1.0, 0x0B, 0x30),
    k("Minus", "-", 11.0, R1, 1.0, 0x0C, 0xBD),
    k("Equal", "=", 12.0, R1, 1.0, 0x0D, 0xBB),
    k("Backspace", "Backspace", 13.0, R1, 2.0, 0x0E, 0x08),
    k("Insert", "Ins", NAV, R1, 1.0, 0xE052, 0x2D),
    k("Home", "Home", NAV + 1.0, R1, 1.0, 0xE047, 0x24),
    k("PageUp", "PgUp", NAV + 2.0, R1, 1.0, 0xE049, 0x21),
    k("NumLock", "Num", NUM, R1, 1.0, 0xE045, 0x90),
    k("NumpadDivide", "/", NUM + 1.0, R1, 1.0, 0xE035, 0x6F),
    k("NumpadMultiply", "*", NUM + 2.0, R1, 1.0, 0x37, 0x6A),
    k("NumpadSubtract", "-", NUM + 3.0, R1, 1.0, 0x4A, 0x6D),
    // Top letter row.
    k("Tab", "Tab", 0.0, R2, 1.5, 0x0F, 0x09),
    k("KeyQ", "Q", 1.5, R2, 1.0, 0x10, 0x51),
    k("KeyW", "W", 2.5, R2, 1.0, 0x11, 0x57),
    k("KeyE", "E", 3.5, R2, 1.0, 0x12, 0x45),
    k("KeyR", "R", 4.5, R2, 1.0, 0x13, 0x52),
    k("KeyT", "T", 5.5, R2, 1.0, 0x14, 0x54),
    k("KeyY", "Y", 6.5, R2, 1.0, 0x15, 0x59),
    k("KeyU", "U", 7.5, R2, 1.0, 0x16, 0x55),
    k("KeyI", "I", 8.5, R2, 1.0, 0x17, 0x49),
    k("KeyO", "O", 9.5, R2, 1.0, 0x18, 0x4F),
    k("KeyP", "P", 10.5, R2, 1.0, 0x19, 0x50),
    k("BracketLeft", "[", 11.5, R2, 1.0, 0x1A, 0xDB),
    k("BracketRight", "]", 12.5, R2, 1.0, 0x1B, 0xDD),
    k("Backslash", "\\", 13.5, R2, 1.5, 0x2B, 0xDC),
    k("Delete", "Del", NAV, R2, 1.0, 0xE053, 0x2E),
    k("End", "End", NAV + 1.0, R2, 1.0, 0xE04F, 0x23),
    k("PageDown", "PgDn", NAV + 2.0, R2, 1.0, 0xE051, 0x22),
    k("Numpad7", "7", NUM, R2, 1.0, 0x47, 0x67),
    k("Numpad8", "8", NUM + 1.0, R2, 1.0, 0x48, 0x68),
    k("Numpad9", "9", NUM + 2.0, R2, 1.0, 0x49, 0x69),
    tall("NumpadAdd", "+", NUM + 3.0, R2, 0x4E, 0x6B),
    // Home row.
    k("CapsLock", "Caps", 0.0, R3, 1.75, 0x3A, 0x14),
    k("KeyA", "A", 1.75, R3, 1.0, 0x1E, 0x41),
    k("KeyS", "S", 2.75, R3, 1.0, 0x1F, 0x53),
    k("KeyD", "D", 3.75, R3, 1.0, 0x20, 0x44),
    k("KeyF", "F", 4.75, R3, 1.0, 0x21, 0x46),
    k("KeyG", "G", 5.75, R3, 1.0, 0x22, 0x47),
    k("KeyH", "H", 6.75, R3, 1.0, 0x23, 0x48),
    k("KeyJ", "J", 7.75, R3, 1.0, 0x24, 0x4A),
    k("KeyK", "K", 8.75, R3, 1.0, 0x25, 0x4B),
    k("KeyL", "L", 9.75, R3, 1.0, 0x26, 0x4C),
    k("Semicolon", ";", 10.75, R3, 1.0, 0x27, 0xBA),
    k("Quote", "'", 11.75, R3, 1.0, 0x28, 0xDE),
    k("Enter", "Enter", 12.75, R3, 2.25, 0x1C, 0x0D),
    k("Numpad4", "4", NUM, R3, 1.0, 0x4B, 0x64),
    k("Numpad5", "5", NUM + 1.0, R3, 1.0, 0x4C, 0x65),
    k("Numpad6", "6", NUM + 2.0, R3, 1.0, 0x4D, 0x66),
    // Bottom letter row.
    k("ShiftLeft", "Shift", 0.0, R4, 2.25, 0x2A, 0xA0),
    k("IntlBackslash", "\\", 1.25, R4, 1.0, 0x56, 0xE2),
    k("KeyZ", "Z", 2.25, R4, 1.0, 0x2C, 0x5A),
    k("KeyX", "X", 3.25, R4, 1.0, 0x2D, 0x58),
    k("KeyC", "C", 4.25, R4, 1.0, 0x2E, 0x43),
    k("KeyV", "V", 5.25, R4, 1.0, 0x2F, 0x56),
    k("KeyB", "B", 6.25, R4, 1.0, 0x30, 0x42),
    k("KeyN", "N", 7.25, R4, 1.0, 0x31, 0x4E),
    k("KeyM", "M", 8.25, R4, 1.0, 0x32, 0x4D),
    k("Comma", ",", 9.25, R4, 1.0, 0x33, 0xBC),
    k("Period", ".", 10.25, R4, 1.0, 0x34, 0xBE),
    k("Slash", "/", 11.25, R4, 1.0, 0x35, 0xBF),
    k("ShiftRight", "Shift", 12.25, R4, 2.75, 0x36, 0xA1),
    k("ArrowUp", "↑", NAV + 1.0, R4, 1.0, 0xE048, 0x26),
    k("Numpad1", "1", NUM, R4, 1.0, 0x4F, 0x61),
    k("Numpad2", "2", NUM + 1.0, R4, 1.0, 0x50, 0x62),
    k("Numpad3", "3", NUM + 2.0, R4, 1.0, 0x51, 0x63),
    tall("NumpadEnter", "Ent", NUM + 3.0, R4, 0xE01C, 0x0D),
    // Space row.
    k("ControlLeft", "Ctrl", 0.0, R5, 1.25, 0x1D, 0xA2),
    k("MetaLeft", "Win", 1.25, R5, 1.25, 0xE05B, 0x5B),
    k("AltLeft", "Alt", 2.5, R5, 1.25, 0x38, 0xA4),
    k("Space", "", 3.75, R5, 6.25, 0x39, 0x20),
    k("AltRight", "Alt", 10.0, R5, 1.25, 0xE038, 0xA5),
    k("MetaRight", "Win", 11.25, R5, 1.25, 0xE05C, 0x5C),
    k("ContextMenu", "Menu", 12.5, R5, 1.25, 0xE05D, 0x5D),
    k("ControlRight", "Ctrl", 13.75, R5, 1.25, 0xE01D, 0xA3),
    k("ArrowLeft", "←", NAV, R5, 1.0, 0xE04B, 0x25),
    k("ArrowDown", "↓", NAV + 1.0, R5, 1.0, 0xE050, 0x28),
    k("ArrowRight", "→", NAV + 2.0, R5, 1.0, 0xE04D, 0x27),
    KeyDef { code: "Numpad0", label: "0", x: NUM, y: R5, w: 2.0, h: 1.0, scan: 0x52, vk: 0x60 },
    k("NumpadDecimal", ".", NUM + 2.0, R5, 1.0, 0x53, 0x6E),
];

/// Full-size, tenkeyless (no numpad), or one of the compact sizes: 75% (the arrows and a column
/// of navigation keys squeezed in beside the main block), 65% (75% without the function row)
/// and 60% (the main block alone).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    #[default]
    Full,
    Tkl,
    SeventyFive,
    SixtyFive,
    Sixty,
}

impl Size {
    pub const ALL: [Size; 5] = [Self::Full, Self::Tkl, Self::SeventyFive, Self::SixtyFive, Self::Sixty];

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "Full-size",
            Self::Tkl => "Tenkeyless (TKL)",
            Self::SeventyFive => "75%",
            Self::SixtyFive => "65%",
            Self::Sixty => "60%",
        }
    }

    /// 65% and 60% boards have no function row: Escape takes the Backquote key's place.
    fn no_f_row(self) -> bool {
        matches!(self, Self::SixtyFive | Self::Sixty)
    }
}

/// ANSI (US: one-row Enter, long left Shift) or ISO (UK and Europe: tall Enter, a key beside a
/// short left Shift).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Ansi,
    Iso,
}

/// What's printed on the keys. `System` reads the active Windows keyboard layout, so any
/// language's letters show; the rest are fixed tables matching the website's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Legend {
    #[default]
    System,
    Qwerty,
    Dvorak,
    Colemak,
    Azerty,
    Qwertz,
}

impl Legend {
    pub const ALL: [Legend; 6] = [Self::System, Self::Qwerty, Self::Dvorak, Self::Colemak, Self::Azerty, Self::Qwertz];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "Match Windows",
            Self::Qwerty => "QWERTY",
            Self::Dvorak => "Dvorak",
            Self::Colemak => "Colemak",
            Self::Azerty => "AZERTY",
            Self::Qwertz => "QWERTZ",
        }
    }
}

/// How the on-screen keyboard is drawn. Display only: keys are counted by position whatever
/// this says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    #[serde(deserialize_with = "or_default")]
    pub size: Size,
    #[serde(deserialize_with = "or_default")]
    pub shape: Shape,
    /// Two halves, a key apart, with the Space bar cut where B meets N.
    #[serde(deserialize_with = "or_default")]
    pub split: bool,
    #[serde(deserialize_with = "or_default")]
    pub legend: Legend,
}

/// Reads a setting, or its default when it's a value this version doesn't know (one a later
/// version wrote), so one odd setting never resets the rest.
pub fn or_default<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// One key as drawn on a [`Board`]. Positions and sizes are in key units.
#[derive(Clone, Copy, Debug)]
pub struct Cap {
    /// Index into [`KEYS`] (and the glows): split boards draw Space as two caps of one key.
    pub key: usize,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// ISO Enter: the lower row is this much narrower on the left.
    pub notch: f32,
}

/// The keys to draw for a [`Layout`], and how big the board is in key units.
pub struct Board {
    pub caps: Vec<Cap>,
    pub width: f32,
    pub height: f32,
}

/// How far a split board's right half moves right, and where its Space bar is cut.
const SPLIT_GAP: f32 = 1.0;
const SPLIT_AT: f32 = 7.25;

/// Keys typed by the left hand on a split board; everything else moves right by [`SPLIT_GAP`].
const LEFT_HAND: &[&str] = &[
    "Escape", "F1", "F2", "F3", "F4", "Backquote", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Tab", "KeyQ",
    "KeyW", "KeyE", "KeyR", "KeyT", "CapsLock", "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "ShiftLeft", "IntlBackslash",
    "KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "ControlLeft", "MetaLeft", "AltLeft",
];

fn is_numpad(code: &str) -> bool {
    code.starts_with("Numpad") || code == "NumLock"
}

/// Where a key goes on a compact board, as (x, y, w) on the full-size grid; `None` leaves it out.
type Place = (&'static str, Option<(f32, f32, f32)>);

/// 75% and 65%: the arrows and a column of navigation keys move in beside the main block, and
/// the right Shift and the keys right of Space shrink to make room. Right Win gives way to Fn,
/// which never reaches Windows.
#[rustfmt::skip]
const COLUMN: &[Place] = &[
    ("PageUp", Some((15.0, R2, 1.0))),
    ("PageDown", Some((15.0, R3, 1.0))),
    ("ShiftRight", Some((12.25, R4, 1.75))),
    ("ArrowUp", Some((14.0, R4, 1.0))),
    ("End", Some((15.0, R4, 1.0))),
    ("AltRight", Some((10.0, R5, 1.0))),
    ("MetaRight", None),
    ("ContextMenu", Some((11.0, R5, 1.0))),
    ("ControlRight", Some((12.0, R5, 1.0))),
    ("ArrowLeft", Some((13.0, R5, 1.0))),
    ("ArrowDown", Some((14.0, R5, 1.0))),
    ("ArrowRight", Some((15.0, R5, 1.0))),
];

/// 75%: the function row closes up (F1–F12 move left, beside Escape; see [`place`]) to fit
/// three more keys at its end, and Home tops the column.
const SEVENTY_FIVE: &[Place] = &[
    ("PrintScreen", Some((13.0, R0, 1.0))),
    ("Insert", Some((14.0, R0, 1.0))),
    ("Delete", Some((15.0, R0, 1.0))),
    ("Home", Some((15.0, R1, 1.0))),
];

/// 65%: Delete tops the column.
const SIXTY_FIVE: &[Place] = &[("Delete", Some((15.0, R1, 1.0)))];

/// 65% and 60%: no function row, so Escape takes Backquote's place.
const NO_F_ROW: &[Place] = &[("Escape", Some((0.0, R1, 1.0))), ("Backquote", None)];

/// Where `size` draws `key`, as (x, y, w) on the full-size grid, or `None` when it leaves the key
/// out. Keys a compact size doesn't move stay put if they're in the main block (and, on 75%,
/// the function row above it).
fn place(size: Size, key: &KeyDef) -> Option<(f32, f32, f32)> {
    let here = Some((key.x, key.y, key.w));
    let moves: &[&[Place]] = match size {
        Size::Full => return here,
        Size::Tkl => return if is_numpad(key.code) { None } else { here },
        Size::SeventyFive => &[COLUMN, SEVENTY_FIVE],
        Size::SixtyFive => &[COLUMN, SIXTY_FIVE, NO_F_ROW],
        Size::Sixty => &[NO_F_ROW],
    };
    if let Some(&(_, to)) = moves.iter().flat_map(|m| m.iter()).find(|(code, _)| *code == key.code) {
        return to;
    }
    if key.y == R0 {
        if size != Size::SeventyFive {
            return None;
        }
        if let Some(n) = key.code.strip_prefix('F').and_then(|n| n.parse::<f32>().ok()) {
            return Some((n, R0, 1.0)); // F1 at 1u, beside Escape, through F12 at 12u.
        }
    }
    if key.x < NAV { here } else { None }
}

/// The board for `layout`. Notched caps (ISO Enter) come first, so the keys beside them are
/// drawn, and hit, on top of the empty corner of their bounds.
pub fn board(layout: Layout) -> Board {
    let iso = layout.shape == Shape::Iso;
    let mut caps = Vec::with_capacity(KEYS.len() + 1);
    for (i, key) in KEYS.iter().enumerate() {
        if key.code == "IntlBackslash" && !iso {
            continue;
        }
        let Some((x, y, w)) = place(layout.size, key) else { continue };
        let mut cap = Cap { key: i, label: label(layout, i), x, y, w, h: key.h, notch: 0.0 };
        if iso {
            // Enter grows down into the home row, Backslash takes its old place there, and the
            // left Shift shortens to make room for IntlBackslash.
            match key.code {
                "Enter" => cap = Cap { x: 13.5, y: R2, w: 1.5, h: 2.0, notch: 0.25, ..cap },
                "Backslash" => cap = Cap { x: 12.75, y: R3, w: 1.0, ..cap },
                "ShiftLeft" => cap.w = 1.25,
                _ => {}
            }
        }
        if layout.split && !LEFT_HAND.contains(&key.code) {
            if key.code == "Space" {
                caps.push(Cap { w: SPLIT_AT - cap.x, ..cap });
                cap = Cap { x: SPLIT_AT + SPLIT_GAP, w: cap.x + cap.w - SPLIT_AT, ..cap };
            } else {
                cap.x += SPLIT_GAP;
            }
        }
        caps.push(cap);
    }
    caps.sort_by_key(|cap| cap.notch == 0.0); // Stable: otherwise in KEYS order.
    // Without a function row, everything moves up into its place.
    let top = if layout.size.no_f_row() { R1 } else { R0 };
    for cap in &mut caps {
        cap.y -= top;
    }
    let width = match layout.size {
        Size::Full => WIDTH_U,
        Size::Tkl => NAV + 3.0,
        Size::SeventyFive | Size::SixtyFive => 16.0,
        Size::Sixty => 15.0,
    } + if layout.split { SPLIT_GAP } else { 0.0 };
    Board { caps, width, height: HEIGHT_U - top }
}

/// What's printed on `KEYS[i]` in `layout`; empty for Space.
fn label(layout: Layout, i: usize) -> &'static str {
    match legend_labels(layout.legend).get(i).copied().flatten() {
        Some(label) => label,
        // UK punctuation by default.
        None if layout.shape == Shape::Iso && KEYS[i].code == "Backslash" => "#",
        None => KEYS[i].label,
    }
}

/// What to call `KEYS[i]` away from the board, where its label alone could mean another key:
/// `A`, `Space`, `Num 1`. Works for keys the board's size leaves out too.
pub fn key_name(layout: Layout, i: usize) -> String {
    let label = label(layout, i);
    match KEYS[i].code {
        "Space" => "Space".into(),
        "CapsLock" => "Caps Lock".into(),
        "NumLock" => "Num Lock".into(),
        "NumpadEnter" => "Num Enter".into(),
        code if is_numpad(code) => format!("Num {label}"),
        _ => label.into(),
    }
}

/// Labels that replace the QWERTY ones, indexed like [`KEYS`].
fn legend_labels(legend: Legend) -> &'static [Option<&'static str>] {
    match legend {
        Legend::System => system::labels(),
        Legend::Qwerty => &[],
        fixed => {
            static TABLES: OnceLock<Vec<Vec<Option<&'static str>>>> = OnceLock::new();
            let tables = TABLES.get_or_init(|| {
                [Legend::Dvorak, Legend::Colemak, Legend::Azerty, Legend::Qwertz].into_iter().map(fixed_labels).collect()
            });
            &tables[fixed as usize - Legend::Dvorak as usize]
        }
    }
}

const DIGITS: &str = "Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0";
const TOP: &str = "KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight";
const HOME: &str = "KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote";
const BOTTOM: &str = "KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash";

/// The website's legend tables (`worker/src/keyboard.ts`). Rows pair codes with one character each.
fn fixed_labels(legend: Legend) -> Vec<Option<&'static str>> {
    type Pairs = &'static [(&'static str, &'static str)];
    let (keys, rows): (Pairs, Pairs) = match legend {
        Legend::Dvorak => (
            &[("Minus", "["), ("Equal", "]"), ("Backslash", "\\")],
            &[(TOP, "',.PYFGCRL/="), (HOME, "AOEUIDHTNS-"), (BOTTOM, ";QJKXBMWVZ")],
        ),
        Legend::Colemak => (&[("Backslash", "\\")], &[(TOP, "QWFPGJLUY;[]"), (HOME, "ARSTDHNEIO'"), (BOTTOM, "ZXCVBKM,./")]),
        Legend::Azerty => (
            &[("Backquote", "²"), ("Minus", ")"), ("Equal", "="), ("Backslash", "*"), ("IntlBackslash", "<")],
            &[(DIGITS, "&é\"'(-è_çà"), (TOP, "AZERTYUIOP^$"), (HOME, "QSDFGHJKLMù"), (BOTTOM, "WXCVBN,;:!")],
        ),
        Legend::Qwertz => (
            &[("Backquote", "^"), ("Minus", "ß"), ("Equal", "´"), ("Backslash", "#"), ("IntlBackslash", "<")],
            &[(TOP, "QWERTZUIOPÜ+"), (HOME, "ASDFGHJKLÖÄ"), (BOTTOM, "YXCVBNM,.-")],
        ),
        Legend::System | Legend::Qwerty => (&[], &[]),
    };
    let mut out = vec![None; KEYS.len()];
    for &(code, label) in keys {
        out[index_of(code).expect(code)] = Some(label);
    }
    for &(codes, chars) in rows {
        let labels = chars.char_indices().map(|(at, c)| &chars[at..at + c.len_utf8()]);
        for (code, label) in codes.split(' ').zip(labels) {
            out[index_of(code).expect(code)] = Some(label);
        }
    }
    out
}

/// Keys that type a character, whose labels [`Legend::System`] reads from Windows.
fn types_a_character(code: &str) -> bool {
    code.starts_with("Key")
        || code.starts_with("Digit")
        || matches!(
            code,
            "Backquote" | "Minus" | "Equal" | "BracketLeft" | "BracketRight" | "Backslash" | "Semicolon" | "Quote" | "Comma"
                | "Period" | "Slash" | "IntlBackslash"
        )
}

/// What a key types with no modifiers held, as a label: letters upper case, as keycaps print them.
fn label_for(typed: &str) -> Option<String> {
    let mut chars = typed.chars();
    let c = chars.next().filter(|c| !c.is_control() && !c.is_whitespace())?;
    if chars.next().is_some() {
        return Some(typed.to_owned()); // A ligature or a dead key's pair: show as typed.
    }
    let mut upper = c.to_uppercase();
    Some(match (upper.next(), upper.next()) {
        (Some(u), None) => u.to_string(),
        _ => c.to_string(), // ß has no single upper-case letter.
    })
}

/// [`Legend::System`]: labels read from the keyboard layout Windows has active for this thread.
mod system {
    #![allow(unsafe_code)]

    use std::sync::Mutex;

    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, MAPVK_VSC_TO_VK, MapVirtualKeyExW, ToUnicodeEx};

    use super::{KEYS, label_for, types_a_character};

    /// `ToUnicodeEx` flag: don't change the keyboard state (Windows 10 1607 and later).
    const NO_STATE_CHANGE: u32 = 0x4;

    /// Labels per layout, worked out once each. Leaked: there are only ever a handful of layouts.
    type Labels = &'static [Option<&'static str>];
    static CACHE: Mutex<Vec<(usize, Labels)>> = Mutex::new(Vec::new());

    pub fn labels() -> Labels {
        // SAFETY: GetKeyboardLayout only reads the calling thread's input locale.
        let layout = unsafe { GetKeyboardLayout(0) };
        let id = layout as usize;
        let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&(_, labels)) = cache.iter().find(|(k, _)| *k == id) {
            return labels;
        }
        let labels: Vec<Option<&'static str>> = KEYS
            .iter()
            .map(|key| {
                if !types_a_character(key.code) {
                    return None;
                }
                let scan = key.scan as u32;
                let state = [0u8; 256];
                let mut buf = [0u16; 8];
                // SAFETY: `state` is the 256-byte array ToUnicodeEx reads and `buf` holds
                // `buf.len()` UTF-16 units. NO_STATE_CHANGE leaves shared dead-key state alone.
                let n = unsafe {
                    let vk = MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout);
                    if vk == 0 {
                        return None;
                    }
                    ToUnicodeEx(vk, scan, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, NO_STATE_CHANGE, layout)
                };
                // Negative: a dead key, which leaves its accent in the buffer.
                let len = if n < 0 { 1 } else { n as usize };
                let typed = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
                label_for(&typed).map(|label| &*Box::leak(label.into_boxed_str()))
            })
            .collect();
        let labels: Labels = Box::leak(labels.into_boxed_slice());
        cache.push((id, labels));
        labels
    }
}

/// Bucket name for keys that are not on the on-screen keyboard (media keys, F13+, …).
pub const OTHER: &str = "Other";

/// Mouse buttons, in the order the counters and glows store them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    pub const ALL: [MouseButton; 5] = [Self::Left, Self::Right, Self::Middle, Self::Back, Self::Forward];
}

/// Glow slots: one per key, one per mouse button, then the scroll wheel.
pub const GLOW_WHEEL: usize = KEYS.len() + 5;
pub const GLOW_COUNT: usize = KEYS.len() + 6;

pub const fn glow_for_button(button: MouseButton) -> usize {
    KEYS.len() + button as usize
}

const VK_CANCEL: u16 = 0x03;
const VK_PAUSE: u16 = 0x13;
const VK_SNAPSHOT: u16 = 0x2C;
const VK_NUMLOCK: u16 = 0x90;
const VK_RETURN: u16 = 0x0D;

/// Index into [`KEYS`] for an OS key event, or `None` for keys the layout doesn't show.
///
/// `scan` is the raw scan code and `extended` the E0-prefix flag, as Windows low-level hooks
/// report them. Pause, Num Lock and Print Screen are matched by virtual key because their scan
/// codes are reported inconsistently (Pause is an E1 sequence that hooks flatten to `0x45`, the
/// same code Num Lock uses).
pub fn lookup(scan: u16, extended: bool, vk: u16) -> Option<usize> {
    match vk {
        VK_PAUSE => return index_of("Pause"),
        VK_CANCEL if extended => return index_of("Pause"), // Ctrl+Pause; without E0 it's Ctrl+Scroll Lock.
        VK_NUMLOCK => return index_of("NumLock"),
        VK_SNAPSHOT => return index_of("PrintScreen"),
        _ => {}
    }
    if scan != 0 && scan <= 0xFF {
        let id = (scan as usize) | if extended { 0x100 } else { 0 };
        if let Some(i) = scan_table()[id] {
            return Some(i as usize);
        }
    }
    // No usable scan code (synthesised events, odd drivers): fall back to the virtual key.
    // Return is shared by Enter and NumpadEnter; without a scan code assume the main one.
    if vk == VK_RETURN {
        return index_of("Enter");
    }
    KEYS.iter().position(|key| key.vk == vk)
}

pub fn index_of(code: &str) -> Option<usize> {
    KEYS.iter().position(|key| key.code == code)
}

/// 512-entry table: low byte is the scan code, bit 8 the extended flag.
fn scan_table() -> &'static [Option<u8>; 512] {
    static TABLE: OnceLock<[Option<u8>; 512]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [None; 512];
        for (i, key) in KEYS.iter().enumerate() {
            let ext = key.scan & 0xFF00 == 0xE000;
            if key.scan & 0xFF00 != 0 && !ext {
                continue; // E1 (Pause): matched by virtual key instead.
            }
            let id = (key.scan & 0xFF) as usize | if ext { 0x100 } else { 0 };
            table[id] = Some(i as u8);
        }
        table
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_and_fit_the_table() {
        assert!(KEYS.len() < 256);
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert_ne!(a.code, b.code, "duplicate code");
                assert!(a.scan != b.scan, "duplicate scan code {:#x} ({} / {})", a.scan, a.code, b.code);
            }
        }
    }

    #[test]
    fn keys_fit_inside_the_layout() {
        for key in KEYS {
            assert!(key.x + key.w <= WIDTH_U + f32::EPSILON, "{} overflows width", key.code);
            assert!(key.y + key.h <= HEIGHT_U + f32::EPSILON, "{} overflows height", key.code);
        }
    }

    fn layout(size: Size, shape: Shape, split: bool) -> Layout {
        Layout { size, shape, split, legend: Legend::Qwerty }
    }

    #[test]
    fn boards_have_the_usual_key_counts() {
        let count = |l: Layout| board(l).caps.len();
        assert_eq!(count(Layout { legend: Legend::Qwerty, ..Layout::default() }), 104);
        assert_eq!(count(layout(Size::Full, Shape::Iso, false)), 105);
        assert_eq!(count(layout(Size::Tkl, Shape::Ansi, false)), 87);
        assert_eq!(count(layout(Size::Tkl, Shape::Iso, false)), 88);
        assert_eq!(count(layout(Size::Tkl, Shape::Iso, true)), 89, "Space in two halves");
        assert_eq!(count(layout(Size::SeventyFive, Shape::Ansi, false)), 84);
        assert_eq!(count(layout(Size::SixtyFive, Shape::Ansi, false)), 68);
        assert_eq!(count(layout(Size::Sixty, Shape::Ansi, false)), 61);
        assert_eq!(count(layout(Size::Sixty, Shape::Iso, false)), 62);
    }

    #[test]
    fn compact_boards_fold_keys_in_beside_the_main_block() {
        let at = |size, code| {
            let b = board(layout(size, Shape::Ansi, false));
            b.caps.iter().find(|c| KEYS[c.key].code == code).map(|c| (c.x, c.y, c.w))
        };
        assert_eq!(at(Size::SeventyFive, "F1"), Some((1.0, R0, 1.0)));
        assert_eq!(at(Size::SeventyFive, "Delete"), Some((15.0, R0, 1.0)));
        assert_eq!(at(Size::SeventyFive, "ArrowUp"), Some((14.0, R4, 1.0)));
        assert_eq!(at(Size::SeventyFive, "ScrollLock"), None);
        assert_eq!(at(Size::SixtyFive, "Escape"), Some((0.0, R0, 1.0)), "Escape in Backquote's place, moved up");
        assert_eq!(at(Size::SixtyFive, "Delete"), Some((15.0, R0, 1.0)));
        assert_eq!(at(Size::SixtyFive, "ArrowRight"), Some((15.0, R5 - R1, 1.0)));
        assert_eq!(at(Size::SixtyFive, "Backquote"), None);
        assert_eq!(at(Size::Sixty, "ShiftRight"), Some((12.25, R4 - R1, 2.75)));
        assert_eq!(at(Size::Sixty, "ArrowUp"), None);
        assert_eq!(at(Size::Sixty, "F5"), None);
        let size = |s| {
            let b = board(layout(s, Shape::Ansi, false));
            (b.width, b.height)
        };
        assert_eq!(size(Size::SeventyFive), (16.0, HEIGHT_U));
        assert_eq!(size(Size::SixtyFive), (16.0, 5.0));
        assert_eq!(size(Size::Sixty), (15.0, 5.0));
    }

    #[test]
    fn every_board_fits_and_nothing_overlaps() {
        for size in Size::ALL {
            for shape in [Shape::Ansi, Shape::Iso] {
                for split in [false, true] {
                    let b = board(layout(size, shape, split));
                    // The notched Enter's bounds include its empty corner; check its two parts.
                    let rects: Vec<(f32, f32, f32, f32, &str)> = b
                        .caps
                        .iter()
                        .flat_map(|c| {
                            let code = KEYS[c.key].code;
                            if c.notch > 0.0 {
                                vec![(c.x, c.y, c.w, 1.0, code), (c.x + c.notch, c.y + 1.0, c.w - c.notch, c.h - 1.0, code)]
                            } else {
                                vec![(c.x, c.y, c.w, c.h, code)]
                            }
                        })
                        .collect();
                    for (i, a) in rects.iter().enumerate() {
                        assert!(a.0 + a.2 <= b.width + 1e-4 && a.1 + a.3 <= b.height + 1e-4, "{} overflows {size:?} {shape:?} {split}", a.4);
                        for c in &rects[i + 1..] {
                            let apart = a.0 + a.2 <= c.0 + 1e-4 || c.0 + c.2 <= a.0 + 1e-4 || a.1 + a.3 <= c.1 + 1e-4 || c.1 + c.3 <= a.1 + 1e-4;
                            assert!(apart, "{} overlaps {} on {size:?} {shape:?} split={split}", a.4, c.4);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn legends_relabel_only_their_keys() {
        let label = |legend, code| {
            let b = board(Layout { shape: Shape::Iso, legend, ..Layout::default() });
            b.caps.iter().find(|c| KEYS[c.key].code == code).map(|c| c.label)
        };
        assert_eq!(label(Legend::Qwerty, "KeyQ"), Some("Q"));
        assert_eq!(label(Legend::Qwerty, "Backslash"), Some("#"), "UK punctuation on ISO");
        assert_eq!(label(Legend::Azerty, "KeyQ"), Some("A"));
        assert_eq!(label(Legend::Azerty, "Digit2"), Some("é"));
        assert_eq!(label(Legend::Qwertz, "KeyY"), Some("Z"));
        assert_eq!(label(Legend::Qwertz, "Quote"), Some("Ä"));
        assert_eq!(label(Legend::Dvorak, "KeyS"), Some("O"));
        assert_eq!(label(Legend::Colemak, "KeyE"), Some("F"));
        assert_eq!(label(Legend::Colemak, "Enter"), Some("Enter"));
    }

    #[test]
    fn typed_characters_become_keycap_labels() {
        assert_eq!(label_for("q").as_deref(), Some("Q"));
        assert_eq!(label_for("ä").as_deref(), Some("Ä"));
        assert_eq!(label_for("ß").as_deref(), Some("ß"));
        assert_eq!(label_for("1").as_deref(), Some("1"));
        assert_eq!(label_for("\u{8}"), None);
        assert_eq!(label_for(""), None);
    }

    #[test]
    fn unknown_layout_values_fall_back_to_defaults() {
        let l: Layout = serde_json::from_str(r#"{"size":"forty","shape":"jis","split":true,"legend":"workman"}"#).unwrap();
        assert_eq!(l, Layout { split: true, ..Layout::default() });
    }

    #[test]
    fn the_iso_key_is_counted() {
        assert_eq!(lookup(0x56, false, 0xE2).map(|i| KEYS[i].code), Some("IntlBackslash"));
    }

    #[test]
    fn extended_flag_separates_twin_keys() {
        let code = |scan, ext, vk| lookup(scan, ext, vk).map(|i| KEYS[i].code);
        assert_eq!(code(0x1C, false, 0x0D), Some("Enter"));
        assert_eq!(code(0x1C, true, 0x0D), Some("NumpadEnter"));
        assert_eq!(code(0x1D, false, 0xA2), Some("ControlLeft"));
        assert_eq!(code(0x1D, true, 0xA3), Some("ControlRight"));
        // Num Lock off: the numpad reports navigation virtual keys but non-extended scan codes.
        assert_eq!(code(0x47, false, 0x24), Some("Numpad7"));
        assert_eq!(code(0x47, true, 0x24), Some("Home"));
    }

    #[test]
    fn awkward_keys_match_by_virtual_key() {
        let code = |scan, ext, vk| lookup(scan, ext, vk).map(|i| KEYS[i].code);
        assert_eq!(code(0x45, false, 0x13), Some("Pause"));
        assert_eq!(code(0x46, true, 0x03), Some("Pause"), "with Ctrl");
        assert_eq!(code(0x46, false, 0x03), Some("ScrollLock"), "with Ctrl");
        assert_eq!(code(0x45, true, 0x90), Some("NumLock"));
        assert_eq!(code(0x37, true, 0x2C), Some("PrintScreen"));
        assert_eq!(code(0, false, 0x41), Some("KeyA"));
        assert_eq!(code(0, false, 0x0D), Some("Enter"));
        assert_eq!(code(0, false, 0xB3), None, "media keys are not on the board");
    }
}
