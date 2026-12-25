import { env } from "cloudflare:workers";
import { KNOWN_CODES } from "./keyboard.ts";
import { json, randomToken, sha256 } from "./util.ts";

const MAX_BODY_BYTES = 256 * 1024;
const MAX_COUNT = 100_000_000; // per field per batch; anything above is nonsense
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const MOUSE_FIELDS = [
	"left",
	"right",
	"middle",
	"back",
	"forward",
	"wheel",
	"hwheel",
	"distance_px",
] as const;
const REASONS = new Set(["threshold", "interval", "manual"]);
const MAX_APPS = 100; // per batch; smaller apps fold into OTHER_APPS
const MAX_APP_NAME = 64;
export const OTHER_APPS = "(other)";

export const TOKEN_PREFIX = "kp_";

export interface Batch {
	id: string;
	device_id: string;
	device_name: string;
	app_version: string;
	started_at: number;
	ended_at: number;
	reason: string;
	keys_total: number;
	keys: Record<string, number>;
	mouse: Record<(typeof MOUSE_FIELDS)[number], number>;
	/** Keypresses per app; empty unless the user turned on app tracking in the desktop app. */
	apps: Record<string, number>;
}

class Invalid extends Error {}

const isCount = (v: unknown): v is number =>
	Number.isSafeInteger(v) && (v as number) >= 0 && (v as number) <= MAX_COUNT;

function shortString(v: unknown, field: string, max: number): string {
	if (typeof v !== "string" || !v.trim()) throw new Invalid(`${field} must be a non-empty string`);
	return v.trim().slice(0, max);
}

/** Lowercase file name with no path or control characters: `C:\Apps\Code.exe` becomes `code.exe`. */
export function normalizeApp(name: string): string {
	let printable = "";
	for (const c of name) if (c >= " " && c !== "\x7f") printable += c;
	const base = (printable.split(/[\\/]/).pop() ?? "").trim();
	return base.toLowerCase().slice(0, MAX_APP_NAME).trim() || "unknown";
}

function parseApps(raw: unknown): Record<string, number> {
	if (raw === undefined || raw === null) return {};
	if (typeof raw !== "object" || Array.isArray(raw)) throw new Invalid("apps must be an object");
	const merged = new Map<string, number>();
	for (const [name, count] of Object.entries(raw as Record<string, unknown>)) {
		if (!isCount(count))
			throw new Invalid(`apps.${name.slice(0, 40)} must be a non-negative integer`);
		if (count === 0) continue;
		const app = normalizeApp(name);
		merged.set(app, (merged.get(app) ?? 0) + count);
	}
	const ranked = [...merged].sort((a, b) => b[1] - a[1]);
	const apps = Object.fromEntries(ranked.slice(0, MAX_APPS));
	const rest = ranked.slice(MAX_APPS).reduce((sum, [, n]) => sum + n, 0);
	if (rest) apps[OTHER_APPS] = (apps[OTHER_APPS] ?? 0) + rest;
	return apps;
}

/** The app sets a refused batch aside for good, so a blank name or a wrong clock is corrected instead. */
export function parseBatch(raw: unknown, now = Date.now()): Batch {
	if (!raw || typeof raw !== "object" || Array.isArray(raw))
		throw new Invalid("body must be a JSON object");
	const b = raw as Record<string, unknown>;

	if (typeof b.id !== "string" || !UUID.test(b.id)) throw new Invalid("id must be a UUID");
	if (typeof b.device_id !== "string" || !UUID.test(b.device_id))
		throw new Invalid("device_id must be a UUID");
	if (typeof b.device_name !== "string") throw new Invalid("device_name must be a string");
	const device_name = b.device_name.trim().slice(0, 128) || "keypulse device";
	const app_version = shortString(b.app_version, "app_version", 32);
	if (typeof b.reason !== "string" || !REASONS.has(b.reason))
		throw new Invalid("reason must be threshold, interval or manual");

	if (!Number.isSafeInteger(b.started_at) || !Number.isSafeInteger(b.ended_at))
		throw new Invalid("started_at and ended_at must be integer milliseconds");
	const ended = b.ended_at as number;
	const ended_at = ended > now + 24 * 3600_000 ? now : ended;
	const started_at = Math.min(b.started_at as number, ended_at);
	if (started_at < Date.UTC(2020, 0, 1)) throw new Invalid("started_at is too far in the past");

	if (!isCount(b.keys_total)) throw new Invalid("keys_total must be a non-negative integer");

	if (!b.keys || typeof b.keys !== "object" || Array.isArray(b.keys))
		throw new Invalid("keys must be an object");
	const keys: Record<string, number> = {};
	for (const [code, count] of Object.entries(b.keys as Record<string, unknown>)) {
		if (!isCount(count))
			throw new Invalid(`keys.${code.slice(0, 40)} must be a non-negative integer`);
		if (count === 0) continue;
		const k = KNOWN_CODES.has(code) ? code : "Other";
		keys[k] = (keys[k] ?? 0) + count;
	}

	if (!b.mouse || typeof b.mouse !== "object" || Array.isArray(b.mouse))
		throw new Invalid("mouse must be an object");
	const m = b.mouse as Record<string, unknown>;
	const mouse = {} as Batch["mouse"];
	for (const f of MOUSE_FIELDS) {
		const v = m[f] ?? 0;
		if (!isCount(v)) throw new Invalid(`mouse.${f} must be a non-negative integer`);
		mouse[f] = v;
	}

	return {
		id: b.id.toLowerCase(),
		device_id: b.device_id.toLowerCase(),
		device_name,
		app_version,
		started_at,
		ended_at,
		reason: b.reason,
		keys_total: b.keys_total,
		keys,
		mouse,
		apps: parseApps(b.apps),
	};
}

export async function authenticate(
	request: Request,
): Promise<{ tokenId: string; userSub: string } | null> {
	const header = request.headers.get("Authorization") ?? "";
	const match = /^Bearer\s+(\S+)$/i.exec(header);
	if (!match || !match[1].startsWith(TOKEN_PREFIX)) return null;
	const row = await env.DB.prepare(
		"SELECT id, user_sub FROM upload_tokens WHERE token_hash = ? AND revoked_at IS NULL",
	)
		.bind(await sha256(match[1]))
		.first<{ id: string; user_sub: string }>();
	return row ? { tokenId: row.id, userSub: row.user_sub } : null;
}

export async function handleIngest(request: Request): Promise<Response> {
	const auth = await authenticate(request);
	if (!auth) {
		return new Response(JSON.stringify({ error: "invalid or revoked upload token" }), {
			status: 401,
			headers: {
				"Content-Type": "application/json",
				"WWW-Authenticate": 'Bearer realm="keypulse"',
			},
		});
	}

	const declared = Number(request.headers.get("Content-Length") ?? "0");
	if (declared > MAX_BODY_BYTES) return json({ error: "body too large" }, 413);
	const body = await request.arrayBuffer();
	if (body.byteLength > MAX_BODY_BYTES) return json({ error: "body too large" }, 413);

	let batch: Batch;
	try {
		batch = parseBatch(JSON.parse(new TextDecoder().decode(body)));
	} catch (err) {
		if (err instanceof Invalid) return json({ error: err.message }, 400);
		if (err instanceof SyntaxError) return json({ error: "body is not valid JSON" }, 400);
		throw err;
	}

	const duplicate = !(await storeBatch(auth.userSub, auth.tokenId, batch));
	return json({ ok: true, duplicate });
}

/** Stores a batch and folds it into the aggregates atomically. Returns false if it was already stored. */
export async function storeBatch(
	userSub: string,
	tokenId: string | null,
	batch: Batch,
): Promise<boolean> {
	const db = env.DB;
	const now = Date.now();
	const nonce = randomToken(12);
	const m = batch.mouse;
	const clicks = m.left + m.right + m.middle + m.back + m.forward;
	const scroll = m.wheel + m.hwheel;
	const day = new Date(batch.ended_at).toISOString().slice(0, 10);
	const apps = JSON.stringify(batch.apps);
	const hasApps = Object.keys(batch.apps).length > 0;
	// Aggregate statements only take effect if the first statement inserted the row in this request.
	const mine =
		"EXISTS (SELECT 1 FROM batches WHERE user_sub = ?1 AND id = ?2 AND ingest_nonce = ?3)";

	const results = await db.batch([
		db
			.prepare(
				`INSERT INTO batches (user_sub, id, device_id, token_id, app_version, reason, started_at, ended_at, received_at,
					ingest_nonce, keys_total, keys, m_left, m_right, m_middle, m_back, m_forward, m_wheel, m_hwheel, m_distance_px, apps)
				 VALUES (?1, ?2, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?3, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
				 ON CONFLICT (user_sub, id) DO NOTHING`,
			)
			.bind(
				userSub,
				batch.id,
				nonce,
				batch.device_id,
				tokenId,
				batch.app_version,
				batch.reason,
				batch.started_at,
				batch.ended_at,
				now,
				batch.keys_total,
				JSON.stringify(batch.keys),
				m.left,
				m.right,
				m.middle,
				m.back,
				m.forward,
				m.wheel,
				m.hwheel,
				m.distance_px,
				hasApps ? apps : null,
			),
		db
			.prepare(
				`INSERT INTO devices (user_sub, device_id, name, app_version, first_seen_at, last_seen_at, keys_total, batches)
				 SELECT ?1, ?4, ?5, ?6, ?7, ?7, ?8, 1 WHERE ${mine}
				 ON CONFLICT (user_sub, device_id) DO UPDATE SET
					name = excluded.name, app_version = excluded.app_version,
					last_seen_at = max(last_seen_at, excluded.last_seen_at),
					keys_total = keys_total + excluded.keys_total, batches = batches + 1`,
			)
			.bind(
				userSub,
				batch.id,
				nonce,
				batch.device_id,
				batch.device_name,
				batch.app_version,
				batch.ended_at,
				batch.keys_total,
			),
		db
			.prepare(
				`INSERT INTO key_totals (user_sub, device_id, code, count)
				 SELECT ?1, ?4, j.key, j.value FROM json_each(?5) AS j WHERE ${mine}
				 ON CONFLICT (user_sub, device_id, code) DO UPDATE SET count = count + excluded.count`,
			)
			.bind(userSub, batch.id, nonce, batch.device_id, JSON.stringify(batch.keys)),
		db
			.prepare(
				`INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px)
				 SELECT ?1, ?4, ?5, ?6, ?7, ?8, ?9 WHERE ${mine}
				 ON CONFLICT (user_sub, device_id, day) DO UPDATE SET
					keys = keys + excluded.keys, clicks = clicks + excluded.clicks,
					scroll = scroll + excluded.scroll, distance_px = distance_px + excluded.distance_px`,
			)
			.bind(
				userSub,
				batch.id,
				nonce,
				batch.device_id,
				day,
				batch.keys_total,
				clicks,
				scroll,
				m.distance_px,
			),
		db
			.prepare(
				`INSERT INTO app_daily (user_sub, device_id, day, app, keys)
				 SELECT ?1, ?4, ?5, j.key, j.value FROM json_each(?6) AS j WHERE ${mine}
				 ON CONFLICT (user_sub, device_id, day, app) DO UPDATE SET keys = keys + excluded.keys`,
			)
			.bind(userSub, batch.id, nonce, batch.device_id, day, apps),
		db.prepare("UPDATE upload_tokens SET last_used_at = ?1 WHERE id = ?2").bind(now, tokenId),
	]);
	return (results[0]?.meta.changes ?? 0) > 0;
}
