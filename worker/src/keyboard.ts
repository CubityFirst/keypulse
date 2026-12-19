// Keyboards keyed by KeyboardEvent.code. Units are key widths (1u).
//
// The app records physical keys, so a layout only changes how the board is drawn: its shape
// (ANSI or ISO, joined or split), its size (full-size, tenkeyless, 75%, 65% or 60%) and the
// labels printed on the keys (QWERTY, Dvorak, …).

export interface KeyCap {
	code: string;
	label: string;
	x: number;
	y: number;
	w: number;
	h: number;
	/** ISO Enter: the lower row is this many units narrower on the left. */
	notch?: number;
}

type Spec = [code: string, label: string, w?: number, h?: number] | number;

function row(caps: KeyCap[], y: number, x0: number, keys: Spec[]) {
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
const SPLIT_GAP = 1;

function build(iso: boolean): KeyCap[] {
	const caps: KeyCap[] = [];
	// Function row
	row(caps, 0, 0, [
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
	row(caps, 0, NAV, [
		["PrintScreen", "PrtSc"],
		["ScrollLock", "ScrLk"],
		["Pause", "Pause"],
	]);

	// Number row
	row(caps, 1.25, 0, [
		["Backquote", "`"],
		..."1234567890".split("").map((d) => [`Digit${d}`, d] as [string, string]),
		["Minus", "-"],
		["Equal", "="],
		["Backspace", "Backspace", 2],
	]);
	row(caps, 1.25, NAV, [
		["Insert", "Ins"],
		["Home", "Home"],
		["PageUp", "PgUp"],
	]);
	row(caps, 1.25, PAD, [
		["NumLock", "Num"],
		["NumpadDivide", "/"],
		["NumpadMultiply", "*"],
		["NumpadSubtract", "-"],
	]);

	// Top letter row. ISO moves Backslash down a row and makes Enter two rows tall.
	row(caps, 2.25, 0, [
		["Tab", "Tab", 1.5],
		...letters("QWERTYUIOP"),
		["BracketLeft", "["],
		["BracketRight", "]"],
		iso ? ["Enter", "Enter", 1.5, 2] : ["Backslash", "\\", 1.5],
	]);
	if (iso) caps[caps.length - 1].notch = 0.25;
	row(caps, 2.25, NAV, [
		["Delete", "Del"],
		["End", "End"],
		["PageDown", "PgDn"],
	]);
	row(caps, 2.25, PAD, [
		["Numpad7", "7"],
		["Numpad8", "8"],
		["Numpad9", "9"],
		["NumpadAdd", "+", 1, 2],
	]);

	// Home row
	row(caps, 3.25, 0, [
		["CapsLock", "Caps", 1.75],
		...letters("ASDFGHJKL"),
		["Semicolon", ";"],
		["Quote", "'"],
		iso ? ["Backslash", "#"] : ["Enter", "Enter", 2.25],
	]);
	row(caps, 3.25, PAD, [
		["Numpad4", "4"],
		["Numpad5", "5"],
		["Numpad6", "6"],
	]);

	// Bottom letter row. ISO splits the left Shift to fit one more key.
	row(caps, 4.25, 0, [
		...(iso
			? ([
					["ShiftLeft", "Shift", 1.25],
					["IntlBackslash", "\\"],
				] as Spec[])
			: ([["ShiftLeft", "Shift", 2.25]] as Spec[])),
		...letters("ZXCVBNM"),
		["Comma", ","],
		["Period", "."],
		["Slash", "/"],
		["ShiftRight", "Shift", 2.75],
	]);
	row(caps, 4.25, NAV + 1, [["ArrowUp", "↑"]]);
	row(caps, 4.25, PAD, [
		["Numpad1", "1"],
		["Numpad2", "2"],
		["Numpad3", "3"],
		["NumpadEnter", "Ent", 1, 2],
	]);

	// Space row
	row(caps, 5.25, 0, [
		["ControlLeft", "Ctrl", 1.25],
		["MetaLeft", "Win", 1.25],
		["AltLeft", "Alt", 1.25],
		["Space", "", 6.25],
		["AltRight", "Alt", 1.25],
		["MetaRight", "Win", 1.25],
		["ContextMenu", "Menu", 1.25],
		["ControlRight", "Ctrl", 1.25],
	]);
	row(caps, 5.25, NAV, [
		["ArrowLeft", "←"],
		["ArrowDown", "↓"],
		["ArrowRight", "→"],
	]);
	row(caps, 5.25, PAD, [
		["Numpad0", "0", 2],
		["NumpadDecimal", "."],
	]);
	return caps;
}

// Keys typed by the left hand on a split board; everything else moves right by SPLIT_GAP.
const LEFT_HAND = new Set([
	"Escape",
	"F1",
	"F2",
	"F3",
	"F4",
	"Backquote",
	"Digit1",
	"Digit2",
	"Digit3",
	"Digit4",
	"Digit5",
	"Tab",
	"KeyQ",
	"KeyW",
	"KeyE",
	"KeyR",
	"KeyT",
	"CapsLock",
	"KeyA",
	"KeyS",
	"KeyD",
	"KeyF",
	"KeyG",
	"ShiftLeft",
	"IntlBackslash",
	"KeyZ",
	"KeyX",
	"KeyC",
	"KeyV",
	"KeyB",
	"ControlLeft",
	"MetaLeft",
	"AltLeft",
]);
const SPLIT_AT = 7.25; // where B meets N: the Space bar is cut here into one per half

function split(caps: KeyCap[]): KeyCap[] {
	return caps.flatMap((cap) => {
		if (cap.code === "Space") {
			return [
				{ ...cap, w: SPLIT_AT - cap.x },
				{ ...cap, x: SPLIT_AT + SPLIT_GAP, w: cap.x + cap.w - SPLIT_AT },
			];
		}
		return LEFT_HAND.has(cap.code) ? [cap] : [{ ...cap, x: cap.x + SPLIT_GAP }];
	});
}

// ---------------------------------------------------------------------------
// Key labels. Only keys that differ from the QWERTY labels above are listed. ISO boards default to
// UK punctuation (# by Enter, \ by left Shift); Dvorak and Colemak keep US punctuation.

type Labels = Record<string, string>;
const lettersAt = (rows: [codes: string, labels: string][]): Labels => {
	const out: Labels = {};
	for (const [codes, labels] of rows) {
		const cs = codes.split(" ");
		const ls = labels.split("");
		cs.forEach((c, i) => (out[c] = ls[i]));
	}
	return out;
};
const DIGITS = "Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0";
const TOP = "KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight";
const HOME = "KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote";
const BOTTOM = "KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash";

export const LEGENDS = {
	qwerty: { name: "QWERTY", labels: {} },
	dvorak: {
		name: "Dvorak",
		labels: {
			Minus: "[",
			Backslash: "\\",
			Equal: "]",
			...lettersAt([
				[TOP, "',.PYFGCRL/="],
				[HOME, "AOEUIDHTNS-"],
				[BOTTOM, ";QJKXBMWVZ"],
			]),
		},
	},
	colemak: {
		name: "Colemak",
		labels: {
			Backslash: "\\",
			...lettersAt([
				[TOP, "QWFPGJLUY;[]"],
				[HOME, "ARSTDHNEIO'"],
				[BOTTOM, "ZXCVBKM,./"],
			]),
		},
	},
	azerty: {
		name: "AZERTY (French)",
		labels: {
			Backquote: "²",
			Minus: ")",
			Equal: "=",
			Backslash: "*",
			IntlBackslash: "<",
			...lettersAt([
				[DIGITS, "&é\"'(-è_çà"],
				[TOP, "AZERTYUIOP^$"],
				[HOME, "QSDFGHJKLMù"],
				[BOTTOM, "WXCVBN,;:!"],
			]),
		},
	},
	qwertz: {
		name: "QWERTZ (German)",
		labels: {
			Backquote: "^",
			Minus: "ß",
			Equal: "´",
			Backslash: "#",
			IntlBackslash: "<",
			...lettersAt([
				[TOP, "QWERTZUIOPÜ+"],
				[HOME, "ASDFGHJKLÖÄ"],
				[BOTTOM, "YXCVBNM,.-"],
			]),
		},
	},
} satisfies Record<string, { name: string; labels: Labels }>;

export const SHAPES = {
	ansi: "ANSI (US)",
	iso: "ISO (UK and Europe)",
	ansi_split: "Split ANSI",
	iso_split: "Split ISO",
} as const;

/**
 * Tenkeyless drops the numpad cluster; every other key stays where it is. 75% squeezes the arrows
 * and a column of navigation keys in beside the main block, 65% is that without the function row,
 * and 60% is the main block alone. Matches the desktop app (src/keyboard.rs).
 */
export const SIZES = {
	full: "Full-size",
	tkl: "Tenkeyless (no numpad)",
	seventy_five: "75% (compact, with F-keys)",
	sixty_five: "65% (no F-keys)",
	sixty: "60% (no arrows)",
} as const;

export type Legend = keyof typeof LEGENDS;
export type Shape = keyof typeof SHAPES;
export type Size = keyof typeof SIZES;
export interface KeyboardLayout {
	shape: Shape;
	size: Size;
	legend: Legend;
}
export const DEFAULT_LAYOUT: KeyboardLayout = { shape: "ansi", size: "full", legend: "qwerty" };

export const isShape = (v: unknown): v is Shape =>
	typeof v === "string" && Object.hasOwn(SHAPES, v);
export const isSize = (v: unknown): v is Size => typeof v === "string" && Object.hasOwn(SIZES, v);
export const isLegend = (v: unknown): v is Legend =>
	typeof v === "string" && Object.hasOwn(LEGENDS, v);

/** The numpad cluster, which a tenkeyless board leaves out. */
export const isNumpad = (code: string) => code === "NumLock" || code.startsWith("Numpad");

/** Where a compact size puts a key: [x, y, w] on the full-size grid, or null to leave it out. */
type Place = [x: number, y: number, w: number] | null;

// 75% and 65%: the arrows and a column of navigation keys move in beside the main block, and the
// right Shift and the keys right of Space shrink to make room. Right Win gives way to Fn, which
// never reaches the computer.
const COLUMN: Record<string, Place> = {
	PageUp: [15, 2.25, 1],
	PageDown: [15, 3.25, 1],
	ShiftRight: [12.25, 4.25, 1.75],
	ArrowUp: [14, 4.25, 1],
	End: [15, 4.25, 1],
	AltRight: [10, 5.25, 1],
	MetaRight: null,
	ContextMenu: [11, 5.25, 1],
	ControlRight: [12, 5.25, 1],
	ArrowLeft: [13, 5.25, 1],
	ArrowDown: [14, 5.25, 1],
	ArrowRight: [15, 5.25, 1],
};
// 65% and 60%: no function row, so Escape takes Backquote's place.
const NO_F_ROW: Record<string, Place> = { Escape: [0, 1.25, 1], Backquote: null };

type Compact = "seventy_five" | "sixty_five" | "sixty";
const MOVES: Record<Compact, Record<string, Place>> = {
	// The function row closes up (F1 to F12 beside Escape) to fit three more keys at its end.
	seventy_five: {
		...COLUMN,
		...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, [i + 1, 0, 1]])),
		PrintScreen: [13, 0, 1],
		Insert: [14, 0, 1],
		Delete: [15, 0, 1],
		Home: [15, 1.25, 1],
	},
	sixty_five: { ...COLUMN, ...NO_F_ROW, Delete: [15, 1.25, 1] },
	sixty: NO_F_ROW,
};
const isCompact = (size: Size): size is Compact => size in MOVES;

/**
 * A full-size board's caps redrawn at a compact size. Keys it doesn't move stay put if they're in
 * the main block (and, on 75%, the function row above it); without a function row the rest
 * moves up into its place.
 */
function compact(caps: KeyCap[], size: Compact): KeyCap[] {
	const top = size === "seventy_five" ? 0 : 1.25;
	return caps.flatMap((cap) => {
		const moves = MOVES[size];
		const to: Place = Object.hasOwn(moves, cap.code)
			? moves[cap.code]
			: cap.x < NAV && (cap.y > 0 || top === 0)
				? [cap.x, cap.y, cap.w]
				: null;
		return to ? [{ ...cap, x: to[0], y: to[1] - top, w: to[2] }] : [];
	});
}

export interface Board {
	caps: readonly KeyCap[];
	width: number;
	height: number;
}

const boards = new Map<string, Board>();

/** The keys to draw for a layout. Cached; callers must not mutate the result. */
export function board(layout: KeyboardLayout = DEFAULT_LAYOUT): Board {
	const id = `${layout.shape}/${layout.size}/${layout.legend}`;
	const hit = boards.get(id);
	if (hit) return hit;
	const iso = layout.shape.startsWith("iso");
	const isSplit = layout.shape.endsWith("_split");
	const labels: Labels = LEGENDS[layout.legend].labels;
	const size = layout.size;
	let caps = build(iso).map((c) => (c.code in labels ? { ...c, label: labels[c.code] } : c));
	if (size === "tkl") caps = caps.filter((c) => !isNumpad(c.code));
	if (isCompact(size)) caps = compact(caps, size);
	if (isSplit) caps = split(caps);
	// TKL ends after the navigation cluster (three keys wide); full-size after the 4u numpad;
	// 75% and 65% after their 1u column, 60% after the main block.
	const WIDTHS: Record<Size, number> = {
		full: PAD + 4,
		tkl: NAV + 3,
		seventy_five: 16,
		sixty_five: 16,
		sixty: 15,
	};
	const b: Board = {
		caps,
		width: WIDTHS[size] + (isSplit ? SPLIT_GAP : 0),
		height: size === "sixty_five" || size === "sixty" ? 5 : 6.25,
	};
	boards.set(id, b);
	return b;
}

/** Codes accepted from the app as-is; anything else is folded into "Other". */
export const KNOWN_CODES: ReadonlySet<string> = new Set([
	...build(false).map((c) => c.code),
	...build(true).map((c) => c.code),
	"Other",
]);
