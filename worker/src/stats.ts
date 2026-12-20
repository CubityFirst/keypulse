import { env } from "cloudflare:workers";

export interface Totals {
	keys: number;
	clicks: number;
	scroll: number;
	distance_px: number;
}

export interface DayRow extends Totals {
	day: string;
}

export interface Device {
	device_id: string;
	name: string;
	app_version: string;
	first_seen_at: number;
	last_seen_at: number;
	keys_total: number;
	batches: number;
}

export interface UploadToken {
	id: string;
	label: string;
	hint: string;
	created_at: number;
	last_used_at: number | null;
}

export interface AppRow {
	app: string;
	keys: number;
}

export interface Dashboard {
	allTime: Totals;
	today: Totals;
	days: DayRow[]; // dense, oldest first
	keys: Map<string, number>;
	devices: Device[];
	deviceFilter: string | null;
	hasToken: boolean;
	/** Keys per app in the range, most first. */
	apps: AppRow[];
	/** Whether the user has any app data at all (any device, any day). */
	hasApps: boolean;
}

const zero = (): Totals => ({ keys: 0, clicks: 0, scroll: 0, distance_px: 0 });
const isoDay = (ms: number) => new Date(ms).toISOString().slice(0, 10);

export async function loadDashboard(
	sub: string,
	deviceFilter: string | null,
	dayCount: number,
): Promise<Dashboard> {
	const db = env.DB;
	const now = Date.now();
	const firstDay = isoDay(now - (dayCount - 1) * 86_400_000);
	const today = isoDay(now);
	// "" means all devices.
	const dev = deviceFilter ?? "";
	const devClause = "(?2 = '' OR device_id = ?2)";

	const [totalsRes, daysRes, keysRes, devicesRes, tokenRes, appsRes, hasAppsRes] = await db.batch([
		db
			.prepare(
				`SELECT coalesce(sum(keys),0) keys, coalesce(sum(clicks),0) clicks, coalesce(sum(scroll),0) scroll,
				 coalesce(sum(distance_px),0) distance_px FROM daily WHERE user_sub = ?1 AND ${devClause}`,
			)
			.bind(sub, dev),
		db
			.prepare(
				`SELECT day, sum(keys) keys, sum(clicks) clicks, sum(scroll) scroll, sum(distance_px) distance_px
				 FROM daily WHERE user_sub = ?1 AND ${devClause} AND day >= ?3 GROUP BY day`,
			)
			.bind(sub, dev, firstDay),
		db
			.prepare(
				`SELECT code, sum(count) count FROM key_totals WHERE user_sub = ?1 AND ${devClause} GROUP BY code`,
			)
			.bind(sub, dev),
		db
			.prepare(
				`SELECT device_id, name, app_version, first_seen_at, last_seen_at, keys_total, batches
				 FROM devices WHERE user_sub = ?1 ORDER BY last_seen_at DESC`,
			)
			.bind(sub),
		db
			.prepare(
				`SELECT EXISTS(SELECT 1 FROM upload_tokens WHERE user_sub = ?1 AND revoked_at IS NULL) has_token`,
			)
			.bind(sub),
		db
			.prepare(
				`SELECT app, sum(keys) keys FROM app_daily WHERE user_sub = ?1 AND ${devClause} AND day >= ?3
				 GROUP BY app ORDER BY keys DESC, app`,
			)
			.bind(sub, dev, firstDay),
		hasAppsStmt(sub),
	]);

	const byDay = new Map((daysRes.results as unknown as DayRow[]).map((r) => [r.day, r]));
	const days: DayRow[] = [];
	for (let i = dayCount - 1; i >= 0; i--) {
		const day = isoDay(now - i * 86_400_000);
		days.push(byDay.get(day) ?? { day, ...zero() });
	}

	return {
		allTime: (totalsRes.results[0] as unknown as Totals) ?? zero(),
		today: byDay.get(today) ?? zero(),
		days,
		keys: new Map(
			(keysRes.results as Array<{ code: string; count: number }>).map((r) => [r.code, r.count]),
		),
		devices: devicesRes.results as unknown as Device[],
		deviceFilter,
		hasToken: (tokenRes.results[0] as { has_token: number } | undefined)?.has_token === 1,
		apps: appsRes.results as unknown as AppRow[],
		hasApps: (hasAppsRes.results[0] as { has_apps: number } | undefined)?.has_apps === 1,
	};
}

function hasAppsStmt(sub: string) {
	return env.DB.prepare("SELECT EXISTS(SELECT 1 FROM app_daily WHERE user_sub = ?) has_apps").bind(
		sub,
	);
}

export async function hasAppData(sub: string): Promise<boolean> {
	return (await hasAppsStmt(sub).first<{ has_apps: number }>())?.has_apps === 1;
}

/** Deletes the user's per-app counts, keeping every other count. */
export async function deleteAppData(sub: string): Promise<void> {
	await env.DB.batch([
		env.DB.prepare("DELETE FROM app_daily WHERE user_sub = ?").bind(sub),
		env.DB.prepare("UPDATE batches SET apps = NULL WHERE user_sub = ? AND apps IS NOT NULL").bind(
			sub,
		),
	]);
}

/** Tables holding uploaded counts. Account deletion (syncDeletedUsers) also clears these. */
const DATA_TABLES = ["batches", "devices", "key_totals", "daily", "app_daily"] as const;

export async function hasAnyData(sub: string): Promise<boolean> {
	const row = await env.DB.prepare(
		"SELECT EXISTS(SELECT 1 FROM batches WHERE user_sub = ?1) OR EXISTS(SELECT 1 FROM devices WHERE user_sub = ?1) has_data",
	)
		.bind(sub)
		.first<{ has_data: number }>();
	return row?.has_data === 1;
}

/**
 * Deletes every count the user has uploaded, in one transaction. Keeps the account, sign-in,
 * upload tokens and profile settings, so connected apps carry on and start a fresh history.
 */
export async function deleteAllData(sub: string): Promise<void> {
	await env.DB.batch(
		DATA_TABLES.map((t) => env.DB.prepare(`DELETE FROM ${t} WHERE user_sub = ?`).bind(sub)),
	);
}

export async function listTokens(sub: string): Promise<UploadToken[]> {
	const res = await env.DB.prepare(
		`SELECT id, label, hint, created_at, last_used_at FROM upload_tokens
		 WHERE user_sub = ? AND revoked_at IS NULL ORDER BY created_at DESC`,
	)
		.bind(sub)
		.all<UploadToken>();
	return res.results;
}

export async function listDevices(sub: string): Promise<Device[]> {
	const res = await env.DB.prepare(
		`SELECT device_id, name, app_version, first_seen_at, last_seen_at, keys_total, batches
		 FROM devices WHERE user_sub = ? ORDER BY last_seen_at DESC`,
	)
		.bind(sub)
		.all<Device>();
	return res.results;
}

// ---------------------------------------------------------------------------
// Public profile (/@handle). Deliberately separate from loadDashboard: it only ever
// reads what a public page may show.

export interface PublicProfile {
	/** All-time totals, as current as the last ingest. */
	totals: Totals;
	/** Per-key totals, only loaded for the heatmap level. Never rendered as numbers. */
	keys: Map<string, number> | null;
	keysTotal: number;
}

export async function loadPublicProfile(
	sub: string,
	level: "counts" | "heatmap",
): Promise<PublicProfile> {
	const db = env.DB;
	const totalsStmt = db
		.prepare(
			`SELECT coalesce(sum(keys),0) keys, coalesce(sum(clicks),0) clicks, coalesce(sum(scroll),0) scroll,
			 coalesce(sum(distance_px),0) distance_px FROM daily WHERE user_sub = ?`,
		)
		.bind(sub);
	if (level !== "heatmap") {
		const totals = (await totalsStmt.first<Totals>()) ?? zero();
		return { totals, keys: null, keysTotal: 0 };
	}
	const [totalsRes, keysRes] = await db.batch([
		totalsStmt,
		db
			.prepare("SELECT code, sum(count) count FROM key_totals WHERE user_sub = ? GROUP BY code")
			.bind(sub),
	]);
	const rows = keysRes.results as Array<{ code: string; count: number }>;
	return {
		totals: (totalsRes.results[0] as unknown as Totals) ?? zero(),
		keys: new Map(rows.map((r) => [r.code, r.count])),
		keysTotal: rows.reduce((s, r) => s + r.count, 0),
	};
}
