// Opt-in public profiles at /@handle.

import { env } from "cloudflare:workers";
import { accountStanding } from "./auth.ts";
import { DEFAULT_LAYOUT, type KeyboardLayout, isLegend, isShape, isSize } from "./keyboard.ts";
import { loadPublicProfile } from "./stats.ts";
import { isLocalDev, redirect } from "./util.ts";
import * as views from "./views.ts";

export const HANDLE = /^[a-z0-9_]{3,30}$/;
// Any single-segment /@… path is ours; invalid handles get the same 404 as private or unknown ones.
// Shared links sometimes gain a trailing slash or an encoded @.
export const PUBLIC_PATH = /^\/(?:@|%40)([^/]*)\/?$/;
export const VISIBILITIES = ["private", "counts", "heatmap"] as const;
export type Visibility = (typeof VISIBILITIES)[number];

const RESERVED = new Set([
	"admin",
	"root",
	"support",
	"security",
	"keypulse",
	"cubityfirst",
	"cubityfir",
	"system",
	"me",
	"null",
	"undefined",
	"api",
	"www",
]);
const RENAME_COOLDOWN_MS = 24 * 3600_000;
const STANDING_CACHE_MS = 10 * 60_000;

export interface ProfileSettings {
	handle: string | null;
	visibility: Visibility;
	handleChangedAt: number | null;
	layout: KeyboardLayout;
}

const isVisibility = (v: unknown): v is Visibility =>
	typeof v === "string" && (VISIBILITIES as readonly string[]).includes(v);

/** Stored layout columns to a layout, falling back per field to the default for unknown values. */
export function toLayout(
	row: { keyboard_shape?: unknown; keyboard_size?: unknown; keyboard_legend?: unknown } | null,
) {
	return {
		shape: isShape(row?.keyboard_shape) ? row.keyboard_shape : DEFAULT_LAYOUT.shape,
		size: isSize(row?.keyboard_size) ? row.keyboard_size : DEFAULT_LAYOUT.size,
		legend: isLegend(row?.keyboard_legend) ? row.keyboard_legend : DEFAULT_LAYOUT.legend,
	} satisfies KeyboardLayout;
}

export async function loadProfileSettings(sub: string): Promise<ProfileSettings> {
	const row = await env.DB.prepare(
		"SELECT handle, profile_visibility, handle_changed_at, keyboard_shape, keyboard_size, keyboard_legend FROM users WHERE sub = ?",
	)
		.bind(sub)
		.first<{
			handle: string | null;
			profile_visibility: string;
			handle_changed_at: number | null;
			keyboard_shape: string;
			keyboard_size: string;
			keyboard_legend: string;
		}>();
	return {
		handle: row?.handle ?? null,
		visibility: isVisibility(row?.profile_visibility) ? row.profile_visibility : "private",
		handleChangedAt: row?.handle_changed_at ?? null,
		layout: toLayout(row),
	};
}

export async function loadKeyboardLayout(sub: string): Promise<KeyboardLayout> {
	return toLayout(
		await env.DB.prepare(
			"SELECT keyboard_shape, keyboard_size, keyboard_legend FROM users WHERE sub = ?",
		)
			.bind(sub)
			.first(),
	);
}

/** Messages shown on /account after a save. Keys travel in the redirect's query string. */
export const PROFILE_MESSAGES: Record<string, string> = {
	saved: "Profile settings saved.",
	invalid: "Handles are 3–30 characters: lowercase letters, digits and underscores.",
	reserved: "That handle is reserved. Pick another.",
	taken: "That handle is taken. Pick another.",
	required: "Choose a handle to make your profile public.",
	cooldown: "You can change your handle once every 24 hours. Try again later.",
	visibility: "Choose a privacy level.",
	keyboard: "Choose a keyboard shape, size and key labels from the lists.",
	private_kept: "Saved as private. Your handle wasn't changed: ",
};

type HandleCheck = { ok: true; handle: string | null } | { ok: false; code: string };

function checkHandle(input: string, current: ProfileSettings, now: number): HandleCheck {
	const handle = input.trim().toLowerCase();
	if (handle === (current.handle ?? "")) return { ok: true, handle: current.handle };
	if (handle === "") return { ok: true, handle: null }; // clearing is always allowed
	if (!HANDLE.test(handle)) return { ok: false, code: "invalid" };
	if (RESERVED.has(handle)) return { ok: false, code: "reserved" };
	if (current.handleChangedAt !== null && now - current.handleChangedAt < RENAME_COOLDOWN_MS) {
		return { ok: false, code: "cooldown" };
	}
	return { ok: true, handle };
}

/** POST /account/profile, bound to the signed-in user. Always redirects back to /account (PRG). */
export async function handleProfilePost(request: Request, sub: string): Promise<Response> {
	const form = await request.formData();
	const rawVisibility = form.get("visibility");
	const rawHandle = form.get("handle");
	if (!isVisibility(rawVisibility)) return redirect("/account?profile=visibility#profile");
	const visibility = rawVisibility;
	const now = Date.now();
	const current = await loadProfileSettings(sub);
	// Each layout field is saved only if it's valid. A missing one (e.g. a page loaded before the
	// fields existed) is left as stored. NULL makes the UPDATE keep the column's current value.
	const rawShape = form.get("keyboard_shape");
	const rawSize = form.get("keyboard_size");
	const rawLegend = form.get("keyboard_legend");
	const shape = isShape(rawShape) ? rawShape : null;
	const size = isSize(rawSize) ? rawSize : null;
	const legend = isLegend(rawLegend) ? rawLegend : null;
	const badLayout =
		(rawShape !== null && !shape) || (rawSize !== null && !size) || (rawLegend !== null && !legend);
	// Going private must still work with a bad layout; it just keeps the saved one.
	if (badLayout && visibility !== "private") return redirect("/account?profile=keyboard#profile");
	const savePrivate = () =>
		env.DB.prepare(
			`UPDATE users SET profile_visibility = 'private', keyboard_shape = COALESCE(?, keyboard_shape),
			 keyboard_size = COALESCE(?, keyboard_size), keyboard_legend = COALESCE(?, keyboard_legend)
			 WHERE sub = ?`,
		)
			.bind(shape, size, legend, sub)
			.run();
	const check = checkHandle(typeof rawHandle === "string" ? rawHandle : "", current, now);

	if (!check.ok) {
		if (visibility !== "private") return redirect(`/account?profile=${check.code}#profile`);
		// Going private must always work, even with a bad handle in the field.
		await savePrivate();
		return redirect(`/account?profile=private_kept&detail=${check.code}#profile`);
	}
	if (visibility !== "private" && !check.handle)
		return redirect("/account?profile=required#profile");

	// The first handle isn't a rename; every later change (including clearing) starts the cooldown.
	const changed = check.handle !== current.handle;
	const changedAt = changed && current.handle !== null ? now : current.handleChangedAt;
	try {
		await env.DB.prepare(
			`UPDATE users SET handle = ?, profile_visibility = ?, handle_changed_at = ?,
			 keyboard_shape = COALESCE(?, keyboard_shape), keyboard_size = COALESCE(?, keyboard_size),
			 keyboard_legend = COALESCE(?, keyboard_legend)
			 WHERE sub = ?`,
		)
			.bind(check.handle, visibility, changedAt, shape, size, legend, sub)
			.run();
	} catch (err) {
		if (err instanceof Error && /UNIQUE constraint failed/i.test(err.message)) {
			if (visibility === "private") {
				await savePrivate();
				return redirect("/account?profile=private_kept&detail=taken#profile");
			}
			return redirect("/account?profile=taken#profile");
		}
		throw err;
	}
	return redirect("/account?profile=saved#profile");
}

// ---------------------------------------------------------------------------
// GET /@handle

const NO_INDEX = "noindex, nofollow";

/** The one response for private, unknown, invalid and not-in-good-standing handles. */
export function publicNotFound(): Response {
	const res = views.page(views.notFound(), { title: "Not found", session: null, status: 404 });
	res.headers.set("X-Robots-Tag", NO_INDEX);
	return res;
}

async function standingOk(
	row: { sub: string; standing_ok: number | null; standing_checked_at: number | null },
	url: URL,
): Promise<boolean> {
	if (isLocalDev(url)) return true; // the IdentityService binding isn't running locally
	const now = Date.now();
	if (row.standing_checked_at !== null && now - row.standing_checked_at < STANDING_CACHE_MS) {
		return row.standing_ok === 1;
	}
	const standing = await accountStanding(row.sub);
	if (standing === "unknown") return false; // fail closed: no fresh cache and the RPC failed
	const ok = standing === "active";
	await env.DB.prepare("UPDATE users SET standing_ok = ?, standing_checked_at = ? WHERE sub = ?")
		.bind(ok ? 1 : 0, now, row.sub)
		.run();
	return ok;
}

export async function handlePublicProfile(rawHandle: string, url: URL): Promise<Response> {
	const handle = rawHandle.toLowerCase();
	if (!HANDLE.test(handle)) return publicNotFound();
	const row = await env.DB.prepare(
		"SELECT sub, handle, profile_visibility, standing_ok, standing_checked_at, keyboard_shape, keyboard_size, keyboard_legend FROM users WHERE handle = ?",
	)
		.bind(handle)
		.first<{
			sub: string;
			handle: string;
			profile_visibility: string;
			standing_ok: number | null;
			standing_checked_at: number | null;
			keyboard_shape: string;
			keyboard_size: string;
			keyboard_legend: string;
		}>();
	if (!row || !isVisibility(row.profile_visibility) || row.profile_visibility === "private") {
		return publicNotFound();
	}
	if (!(await standingOk(row, url))) return publicNotFound();

	const level = row.profile_visibility;
	const profile = await loadPublicProfile(row.sub, level);
	const res = views.page(views.publicProfile(row.handle, level, profile, toLayout(row)), {
		title: `@${row.handle}`,
		session: null,
		canonical: `${url.origin}/@${row.handle}`,
	});
	res.headers.set("X-Robots-Tag", NO_INDEX);
	return res;
}
