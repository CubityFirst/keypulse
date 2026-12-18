// Full-size ANSI layout keyed by KeyboardEvent.code. Units are key widths (1u).

export interface KeyCap {
	code: string;
	label: string;
	x: number;
	y: number;
	w: number;
	h: number;
}

const caps: KeyCap[] = [];
function row(
	y: number,
	x0: number,
	keys: Array<[code: string, label: string, w?: number, h?: number] | number>,
) {
	let x = x0;
	for (const k of keys) {
		if (typeof k === "number") {
			x += k; // gap
			continue;
		}
		const [code, label, w = 1, h = 1] = k;
		caps.push({ code, label, x, y, w, h });
		x += w;
	}
}

const letters = (s: string) => s.split("").map((c) => [`Key${c}`, c] as [string, string]);
const NAV = 15.25;
const PAD = 18.5;

// Function row
row(0, 0, [
	["Escape", "Esc"],
	1,
	["F1", "F1"],
	["F2", "F2"],
	["F3", "F3"],
	["F4", "F4"],
	0.5,
	["F5", "F5"],
	["F6", "F6"],
	["F7", "F7"],
	["F8", "F8"],
	0.5,
	["F9", "F9"],
	["F10", "F10"],
	["F11", "F11"],
	["F12", "F12"],
]);
row(0, NAV, [
	["PrintScreen", "PrtSc"],
	["ScrollLock", "ScrLk"],
	["Pause", "Pause"],
]);

// Number row
row(1.25, 0, [
	["Backquote", "`"],
	..."1234567890".split("").map((d) => [`Digit${d}`, d] as [string, string]),
	["Minus", "-"],
	["Equal", "="],
	["Backspace", "Backspace", 2],
]);
row(1.25, NAV, [
	["Insert", "Ins"],
	["Home", "Home"],
	["PageUp", "PgUp"],
]);
row(1.25, PAD, [
	["NumLock", "Num"],
	["NumpadDivide", "/"],
	["NumpadMultiply", "*"],
	["NumpadSubtract", "-"],
]);

// Top letter row
row(2.25, 0, [
	["Tab", "Tab", 1.5],
	...letters("QWERTYUIOP"),
	["BracketLeft", "["],
	["BracketRight", "]"],
	["Backslash", "\\", 1.5],
]);
row(2.25, NAV, [
	["Delete", "Del"],
	["End", "End"],
	["PageDown", "PgDn"],
]);
row(2.25, PAD, [
	["Numpad7", "7"],
	["Numpad8", "8"],
	["Numpad9", "9"],
	["NumpadAdd", "+", 1, 2],
]);

// Home row
row(3.25, 0, [
	["CapsLock", "Caps", 1.75],
	...letters("ASDFGHJKL"),
	["Semicolon", ";"],
	["Quote", "'"],
	["Enter", "Enter", 2.25],
]);
row(3.25, PAD, [
	["Numpad4", "4"],
	["Numpad5", "5"],
	["Numpad6", "6"],
]);

// Bottom letter row
row(4.25, 0, [
	["ShiftLeft", "Shift", 2.25],
	...letters("ZXCVBNM"),
	["Comma", ","],
	["Period", "."],
	["Slash", "/"],
	["ShiftRight", "Shift", 2.75],
]);
row(4.25, NAV + 1, [["ArrowUp", "↑"]]);
row(4.25, PAD, [
	["Numpad1", "1"],
	["Numpad2", "2"],
	["Numpad3", "3"],
	["NumpadEnter", "Ent", 1, 2],
]);

// Space row
row(5.25, 0, [
	["ControlLeft", "Ctrl", 1.25],
	["MetaLeft", "Win", 1.25],
	["AltLeft", "Alt", 1.25],
	["Space", "", 6.25],
	["AltRight", "Alt", 1.25],
	["MetaRight", "Win", 1.25],
	["ContextMenu", "Menu", 1.25],
	["ControlRight", "Ctrl", 1.25],
]);
row(5.25, NAV, [
	["ArrowLeft", "←"],
	["ArrowDown", "↓"],
	["ArrowRight", "→"],
]);
row(5.25, PAD, [
	["Numpad0", "0", 2],
	["NumpadDecimal", "."],
]);

export const KEYBOARD: readonly KeyCap[] = caps;
export const KEYBOARD_WIDTH = PAD + 4;
export const KEYBOARD_HEIGHT = 6.25;

/** Codes accepted from the app as-is; anything else is folded into "Other". */
export const KNOWN_CODES: ReadonlySet<string> = new Set([...caps.map((c) => c.code), "Other"]);
