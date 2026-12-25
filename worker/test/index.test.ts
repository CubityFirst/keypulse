import { applyD1Migrations } from "cloudflare:test";
import { env, exports } from "cloudflare:workers";
import { afterEach, beforeAll, describe, expect, it, vi } from "vite-plus/test";
import type { Session } from "../src/auth.ts";
import { distance, escape, raw, rounded } from "../src/html.ts";
import { parseBatch } from "../src/ingest.ts";
import { KNOWN_CODES, LEGENDS, SHAPES, SIZES, board, isNumpad } from "../src/keyboard.ts";
import { loadDashboard } from "../src/stats.ts";
import { safeReturnTo } from "../src/util.ts";
import { dashboard, keyboardSvg, page } from "../src/views.ts";

const ORIGIN = "https://keypulse.cubityfir.st";
const SUB = "user-1";
const OTHER = "user-2";
let tokenA = "";
let tokenB = "";

async function sha256(v: string) {
	const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(v)));
	return btoa(String.fromCharCode(...d))
		.replaceAll("+", "-")
		.replaceAll("/", "_")
		.replace(/=+$/, "");
}

async function seedUser(sub: string) {
	const token = `kp_test_${sub}_${crypto.randomUUID()}`;
	await env.DB.batch([
		env.DB.prepare("INSERT INTO users (sub, created_at, last_login_at) VALUES (?, 0, 0)").bind(sub),
		env.DB.prepare(
			"INSERT INTO upload_tokens (id, user_sub, label, token_hash, hint, created_at) VALUES (?, ?, 'pc', ?, 'xxxx', 0)",
		).bind(crypto.randomUUID(), sub, await sha256(token)),
	]);
	return token;
}

function batch(overrides: Record<string, unknown> = {}) {
	const ended = Date.UTC(2026, 11, 17, 12);
	return {
		id: crypto.randomUUID(),
		device_id: "11111111-2222-3333-4444-555555555555",
		device_name: "PC-ONE",
		app_version: "0.1.0",
		started_at: ended - 6 * 3600_000,
		ended_at: ended,
		reason: "interval",
		keys_total: 15,
		keys: { KeyA: 10, Space: 4, LaunchMail: 1 },
		mouse: {
			left: 3,
			right: 1,
			middle: 0,
			back: 0,
			forward: 0,
			wheel: 7,
			hwheel: 1,
			distance_px: 900,
		},
		...overrides,
	};
}

const ingest = (token: string, body: unknown) =>
	exports.default.fetch(`${ORIGIN}/v1/ingest`, {
		method: "POST",
		headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
		body: typeof body === "string" ? body : JSON.stringify(body),
	});

beforeAll(async () => {
	await applyD1Migrations(env.DB, env.TEST_MIGRATIONS);
	tokenA = await seedUser(SUB);
	tokenB = await seedUser(OTHER);
});

describe("escape", () => {
	it("escapes every special character, alone or together, and leaves the rest alone", () => {
		expect(["&", "<", ">", '"', "'"].map(escape)).toEqual([
			"&amp;",
			"&lt;",
			"&gt;",
			"&quot;",
			"&#39;",
		]);
		expect(escape(`<a href="?a&b">it's</a>`)).toBe(
			"&lt;a href=&quot;?a&amp;b&quot;&gt;it&#39;s&lt;/a&gt;",
		);
		expect([escape("KeyA é"), escape(1234.5), escape("")]).toEqual(["KeyA é", "1234.5", ""]);
	});
});

describe("distance", () => {
	it("turns pointer pixels into a physical distance at the average PPI", () => {
		expect(distance(0)).toBe("0 cm");
		expect(distance(2_000)).toBe("46 cm");
		expect(distance(773_800)).toBe("179 m");
		expect(distance(10_000_000)).toBe("2.3 km");
		expect(distance(1_000_000_000)).toBe("231 km");
		expect(distance(10_000_000_000)).toBe("2,309 km");
	});
});

describe("ingest", () => {
	it("rejects missing and unknown tokens", async () => {
		expect((await ingest("", batch())).status).toBe(401);
		expect((await ingest("kp_nope", batch())).status).toBe(401);
	});

	it("stores a batch once and aggregates it", async () => {
		const b = batch();
		const first = await ingest(tokenA, b);
		expect(first.status).toBe(200);
		expect(await first.json()).toEqual({ ok: true, duplicate: false });

		const again = await ingest(tokenA, b);
		expect(await again.json()).toEqual({ ok: true, duplicate: true });

		const keys = await env.DB.prepare(
			"SELECT code, count FROM key_totals WHERE user_sub = ? ORDER BY code",
		)
			.bind(SUB)
			.all();
		expect(keys.results).toEqual([
			{ code: "KeyA", count: 10 },
			{ code: "Other", count: 1 },
			{ code: "Space", count: 4 },
		]);
		const day = await env.DB.prepare("SELECT * FROM daily WHERE user_sub = ?").bind(SUB).first();
		expect(day).toMatchObject({
			day: "2026-12-17",
			keys: 15,
			clicks: 4,
			scroll: 8,
			distance_px: 900,
		});
		const dev = await env.DB.prepare("SELECT * FROM devices WHERE user_sub = ?").bind(SUB).first();
		expect(dev).toMatchObject({ name: "PC-ONE", batches: 1, keys_total: 15 });
	});

	it("keeps users' data apart, even with the same batch id", async () => {
		const b = batch();
		await ingest(tokenA, b);
		const res = await ingest(tokenB, { ...b, apps: { "code.exe": 3 } });
		expect(await res.json()).toEqual({ ok: true, duplicate: false });
		const rows = await env.DB.prepare("SELECT user_sub FROM batches WHERE id = ? ORDER BY user_sub")
			.bind(b.id)
			.all();
		expect(rows.results.map((r) => r.user_sub)).toEqual([SUB, OTHER]);
	});

	it("validates the body", async () => {
		expect((await ingest(tokenA, "{nope")).status).toBe(400);
		expect((await ingest(tokenA, batch({ id: "x" }))).status).toBe(400);
		expect((await ingest(tokenA, batch({ keys: { KeyA: -1 } }))).status).toBe(400);
		expect((await ingest(tokenA, batch({ reason: "whenever" }))).status).toBe(400);
		expect((await ingest(tokenA, batch({ device_name: 5 }))).status).toBe(400);
		expect((await ingest(tokenA, "x".repeat(300 * 1024))).status).toBe(413);
	});

	it("corrects a blank name and a wrong clock, since a refused batch is lost", () => {
		const now = Date.UTC(2026, 11, 17, 12);
		const day = 24 * 3600_000;
		expect(parseBatch(batch({ device_name: "  " }), now).device_name).toBe("keypulse device");
		const times = (started_at: number, ended_at: number) => {
			const b = parseBatch(batch({ started_at, ended_at }), now);
			return [b.started_at, b.ended_at];
		};
		expect(times(now + 5000, now)).toEqual([now, now]);
		expect(times(now + 2 * day, now + 3 * day)).toEqual([now, now]);
		expect(times(now - 5000, now + 3 * day)).toEqual([now - 5000, now]);
		expect(times(now, now + day)).toEqual([now, now + day]);
	});

	it("stops accepting a revoked token", async () => {
		await env.DB.prepare("UPDATE upload_tokens SET revoked_at = 1 WHERE user_sub = ?")
			.bind(OTHER)
			.run();
		expect((await ingest(tokenB, batch())).status).toBe(401);
	});
});

describe("account standing", () => {
	async function sessionFor(sub: string, createdAt: number) {
		const cookie = `sess-${crypto.randomUUID()}`;
		await env.DB.prepare(
			"INSERT OR IGNORE INTO users (sub, created_at, last_login_at) VALUES (?, 0, 0)",
		)
			.bind(sub)
			.run();
		await env.DB.prepare(
			"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, 'x', ?, ?)",
		)
			.bind(await sha256(cookie), sub, createdAt, Date.now() + 60_000)
			.run();
		return (path = "/account") =>
			exports.default.fetch(`${ORIGIN}${path}`, {
				headers: { Cookie: `__Host-kp_session=${cookie}` },
				redirect: "manual",
			});
	}

	it("keeps a session for an active account", async () => {
		const get = await sessionFor(SUB, Date.now());
		expect((await get()).status).toBe(200);
	});

	it("ends sessions created before a provider-wide sign-out", async () => {
		const get = await sessionFor("user-3", 1000);
		expect((await get()).status).toBe(303);
	});

	it("ends sessions for unknown accounts", async () => {
		const get = await sessionFor("user-9", Date.now());
		expect((await get()).status).toBe(303);
	});

	it("deletes data for accounts deleted at the provider", async () => {
		const { syncDeletedUsers } = await import("../src/auth.ts");
		expect(
			await env.DB.prepare("SELECT count(*) n FROM batches WHERE user_sub = ?")
				.bind(OTHER)
				.first("n"),
		).toBeGreaterThan(0);
		expect(
			await env.DB.prepare("SELECT count(*) n FROM app_daily WHERE user_sub = ?")
				.bind(OTHER)
				.first("n"),
		).toBe(1);
		expect(await syncDeletedUsers()).toBe(1);
		for (const t of [
			"batches",
			"upload_tokens",
			"devices",
			"key_totals",
			"daily",
			"app_daily",
			"sessions",
		]) {
			expect(
				await env.DB.prepare(`SELECT count(*) n FROM ${t} WHERE user_sub = ?`)
					.bind(OTHER)
					.first("n"),
			).toBe(0);
		}
		expect(
			await env.DB.prepare("SELECT count(*) n FROM users WHERE sub = ?").bind(OTHER).first("n"),
		).toBe(0);
		expect(
			await env.DB.prepare("SELECT count(*) n FROM batches WHERE user_sub = ?")
				.bind(SUB)
				.first("n"),
		).toBeGreaterThan(0);
		// Cursor advanced: a second run finds nothing new.
		expect(await syncDeletedUsers()).toBe(0);
	});
});

describe("site", () => {
	it("shows the sign-in page when signed out", async () => {
		const res = await exports.default.fetch(`${ORIGIN}/`);
		expect(res.status).toBe(200);
		expect(await res.text()).toContain("Sign in with cubityfir.st");
		expect((await exports.default.fetch(`${ORIGIN}/`, { method: "HEAD" })).status).toBe(200);
	});

	it("only returns to its own pages after sign-in", () => {
		for (const bad of [
			"//evil.example",
			"/\\evil.example",
			"/\t/evil.example",
			"/\n/evil.example",
			"https://evil.example",
			"",
			null,
		])
			expect(safeReturnTo(bad)).toBe("/");
		const connect = "/app/connect?redirect_uri=http%3A%2F%2F127.0.0.1%3A5%2Fcallback&state=a";
		for (const good of ["/", "/devices", connect]) expect(safeReturnTo(good)).toBe(good);
	});

	it("links and serves the switch-pulse favicon", async () => {
		const page = await (await exports.default.fetch(`${ORIGIN}/`)).text();
		const href = page.match(/<link rel="icon" href="([^"]+)" type="image\/svg\+xml"/)?.[1];
		expect(href).toMatch(/^\/static\/icon\.svg\?v=/);
		expect(page).toContain('<svg class="brand-mark"');
		for (const path of [href!, "/favicon.ico"]) {
			const res = await exports.default.fetch(`${ORIGIN}${path}`);
			expect(res.status).toBe(200);
			expect(res.headers.get("Content-Type")).toBe("image/svg+xml");
			expect(await res.text()).toContain('viewBox="0 0 512 512"');
		}
	});

	it("redirects protected pages to sign-in, keeping the query", async () => {
		for (const path of ["/devices", "/account", "/account?profile=saved&x=1", "/app/connect"]) {
			const res = await exports.default.fetch(`${ORIGIN}${path}`, { redirect: "manual" });
			expect(res.status).toBe(303);
			expect(res.headers.get("Location")).toBe(`/auth/login?return_to=${encodeURIComponent(path)}`);
		}
	});

	it("answers unknown pages with a 404 when signed out, without starting a sign-in", async () => {
		const flows = () => env.DB.prepare("SELECT count(*) n FROM auth_flows").first<number>("n");
		const before = await flows();
		for (const path of ["/.env", "/config.json", "/wp-login.php?x=1", "/devices/nope"]) {
			let res = await exports.default.fetch(`${ORIGIN}${path}`, { redirect: "manual" });
			// Follow our own redirects, as a crawler would, so a sign-in row would be counted.
			const next = res.headers.get("Location");
			if (next?.startsWith("/"))
				res = await exports.default.fetch(`${ORIGIN}${next}`, { redirect: "manual" });
			expect(await flows()).toBe(before);
			expect(res.status).toBe(404);
			expect(await res.text()).toContain("Not found");
		}
	});

	it("starts an authorization-code + PKCE flow via discovery", async () => {
		const res = await exports.default.fetch(`${ORIGIN}/auth/login`, { redirect: "manual" });
		expect(res.status).toBe(303);
		const loc = new URL(res.headers.get("Location")!);
		expect(loc.origin + loc.pathname).toBe("https://auth.cubityfir.st/oauth/authorize");
		expect(loc.searchParams.get("client_id")).toBe("test-client");
		expect(loc.searchParams.get("redirect_uri")).toBe(`${ORIGIN}/auth/callback`);
		expect(loc.searchParams.get("scope")).toBe("openid profile email roles groups");
		expect(loc.searchParams.get("code_challenge_method")).toBe("S256");
		expect(loc.searchParams.get("state")).toBeTruthy();
		expect(loc.searchParams.get("nonce")).toBeTruthy();
		expect(res.headers.get("Set-Cookie")).toMatch(
			/^__Host-kp_flow=.*HttpOnly; SameSite=Lax.*Secure/,
		);
	});

	it("rejects a callback with no pending flow", async () => {
		const res = await exports.default.fetch(`${ORIGIN}/auth/callback?code=x&state=y`);
		expect(res.status).toBe(400);
	});

	it("keeps the newest sign-in usable when an older tab finishes first", async () => {
		const login = async () => {
			const res = await exports.default.fetch(`${ORIGIN}/auth/login`, { redirect: "manual" });
			return {
				state: new URL(res.headers.get("Location")!).searchParams.get("state")!,
				cookie: res.headers.get("Set-Cookie")!.split(";")[0],
			};
		};
		const older = await login();
		const newer = await login();
		const finish = async (state: string) => {
			const res = await exports.default.fetch(
				`${ORIGIN}/auth/callback?error=access_denied&state=${state}`,
				{ headers: { Cookie: newer.cookie } },
			);
			return res.text();
		};
		expect(await finish(older.state)).toContain("has expired");
		// Reaching the provider's answer means its flow was still there; the second time it's used up.
		expect(await finish(newer.state)).toContain("allow this sign-in");
		expect(await finish(newer.state)).toContain("has expired");
	});

	it("ignores message names that every object has", async () => {
		const cookie = `sess-${crypto.randomUUID()}`;
		await env.DB.prepare(
			"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, 'x', ?, ?)",
		)
			.bind(await sha256(cookie), SUB, Date.now(), Date.now() + 60_000)
			.run();
		for (const query of ["profile=toString", "profile=private_kept&detail=toString"]) {
			const res = await exports.default.fetch(`${ORIGIN}/account?${query}`, {
				headers: { Cookie: `__Host-kp_session=${cookie}` },
			});
			expect(res.status).toBe(200);
			expect(await res.text()).not.toContain("native code");
		}
	});

	it("labels the chart in whole key presses and keeps an emoji initial whole", async () => {
		await seedUser("user-7");
		await env.DB.prepare(
			"INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px) VALUES ('user-7', 'dev-1', ?, 1, 0, 0, 0)",
		)
			.bind(new Date().toISOString().slice(0, 10))
			.run();
		const session = { user: { sub: "user-7", name: "\u{1F980} crab" } } as unknown as Session;
		const chart = String(dashboard(await loadDashboard("user-7", null, 30), 30, session));
		const ticks = [...chart.matchAll(/dominant-baseline="central"\s*>([^<]+)<\/text/g)];
		expect(ticks.map((m) => m[1])).toEqual(["0", "1"]);
		const header = await page(raw(""), { title: "x", session }).text();
		expect(header).toContain("\u{1F980}C");
	});

	it("doesn't ask for an upload token when one exists but nothing is uploaded", async () => {
		const render = async (sub: string) =>
			String(
				dashboard(await loadDashboard(sub, null, 30), 30, {
					user: { sub, name: "Test User" },
				} as unknown as Session),
			);
		await env.DB.prepare(
			"INSERT INTO users (sub, created_at, last_login_at) VALUES ('user-5', 0, 0)",
		).run();
		expect(await render("user-5")).toContain("Create an upload token");
		await seedUser("user-4");
		const withToken = await render("user-4");
		expect(withToken).toContain("Nothing uploaded yet.");
		expect(withToken).toContain("You have an upload token.");
		expect(withToken).not.toContain("Create an upload token");
	});

	it("shows mouse travel on the dashboard as a distance", async () => {
		await seedUser("user-6");
		const day = (offset: number) =>
			new Date(Date.now() - offset * 86_400_000).toISOString().slice(0, 10);
		await env.DB.batch([
			env.DB.prepare(
				"INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px) VALUES ('user-6', 'dev-1', ?, 1, 1, 1, 700000)",
			).bind(day(1)),
			env.DB.prepare(
				"INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px) VALUES ('user-6', 'dev-1', ?, 1, 1, 1, 73800)",
			).bind(day(0)),
		]);
		const page = String(
			dashboard(await loadDashboard("user-6", null, 30), 30, {
				user: { sub: "user-6", name: "Test User" },
			} as unknown as Session),
		);
		expect(page).toContain('title="773,800"');
		expect(page).toContain('<div class="value num">179 m</div>');
		expect(page).toContain("17 m today · at 110 PPI");
	});

	it("rejects cross-site sign-out", async () => {
		const res = await exports.default.fetch(`${ORIGIN}/auth/logout`, {
			method: "POST",
			headers: { Origin: "https://evil.example" },
		});
		expect(res.status).toBe(403);
	});
});

describe("download", () => {
	const API = "https://api.github.com/repos/CubityFirst/keypulse/releases/latest";
	const EXE = "https://github.com/CubityFirst/keypulse/releases/download/v0.1.4/keypulse-v0.1.4-windows-x64.exe";
	const release = {
		tag_name: "v0.1.4",
		assets: [
			{ name: "keypulse-v0.1.4-windows-x64.zip", browser_download_url: EXE.replace(".exe", ".zip") },
			{ name: "keypulse-v0.1.4-windows-x64.exe", browser_download_url: EXE },
			{ name: "latest.json", browser_download_url: EXE.replace(/[^/]+$/, "latest.json") },
		],
	};
	afterEach(() => vi.restoreAllMocks());

	const download = async (reply: () => Response | Promise<Response>) => {
		const seen: string[] = [];
		vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
			seen.push(input instanceof Request ? input.url : String(input));
			return reply();
		});
		const res = await exports.default.fetch(`${ORIGIN}/download`, { redirect: "manual" });
		return { res, seen };
	};

	it("links to it from the header and the landing page", async () => {
		const page = await (await exports.default.fetch(`${ORIGIN}/`)).text();
		expect(page).toContain('<a class="btn sm" href="/download">Download</a>');
		expect(page).toContain('<a class="btn primary" href="/download">Download for Windows</a>');
	});

	it("redirects to the latest release's Windows exe", async () => {
		const { res, seen } = await download(() => Response.json(release));
		expect(seen).toEqual([API]);
		expect(res.status).toBe(302);
		expect(res.headers.get("Location")).toBe(EXE);
	});

	it("falls back to the release page when GitHub fails or there's no exe", async () => {
		const page = "https://github.com/CubityFirst/keypulse/releases/latest";
		for (const reply of [
			() => new Response("rate limited", { status: 403 }),
			() => Promise.reject(new Error("network down")),
			() => Response.json({ ...release, assets: release.assets.filter((a) => !a.name.endsWith(".exe")) }),
			() => Response.json({ assets: [{ name: "keypulse-v9-windows-x64.exe", browser_download_url: "https://evil.example/x.exe" }] }),
		]) {
			const { res } = await download(reply);
			expect(res.status).toBe(302);
			expect(res.headers.get("Location")).toBe(page);
			vi.restoreAllMocks();
		}
	});
});

describe("app connect (loopback + PKCE)", () => {
	const REDIRECT = "http://127.0.0.1:53124/callback";
	const VERIFIER = "v".repeat(20) + "-._~" + "0123456789abcdefghijklmnopqrstuvwxyzABCDEF";
	let challenge = "";
	let cookie = "";

	beforeAll(async () => {
		challenge = await sha256(VERIFIER);
		cookie = `sess-${crypto.randomUUID()}`;
		await env.DB.prepare(
			"UPDATE users SET email = 'one@example.com', name = 'User One' WHERE sub = ?",
		)
			.bind(SUB)
			.run();
		await env.DB.prepare(
			"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, 'x', ?, ?)",
		)
			.bind(await sha256(cookie), SUB, Date.now(), Date.now() + 600_000)
			.run();
	});

	const params = (over: Record<string, string> = {}) =>
		new URLSearchParams({
			redirect_uri: REDIRECT,
			state: "state-0123456789abcdef",
			code_challenge: challenge,
			code_challenge_method: "S256",
			device_name: "  DESK-PC  ",
			device_id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
			...over,
		});
	const getConnect = (p: URLSearchParams, withCookie = true) =>
		exports.default.fetch(`${ORIGIN}/app/connect?${p.toString()}`, {
			headers: withCookie ? { Cookie: `__Host-kp_session=${cookie}` } : {},
			redirect: "manual",
		});
	const postConnect = (p: URLSearchParams, decision: string, origin = ORIGIN) => {
		const body = new URLSearchParams(p);
		body.set("decision", decision);
		return exports.default.fetch(`${ORIGIN}/app/connect`, {
			method: "POST",
			headers: {
				Cookie: `__Host-kp_session=${cookie}`,
				Origin: origin,
				"Content-Type": "application/x-www-form-urlencoded",
			},
			body,
			redirect: "manual",
		});
	};
	const exchange = (body: unknown) =>
		exports.default.fetch(`${ORIGIN}/app/token`, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: typeof body === "string" ? body : JSON.stringify(body),
		});
	async function allow() {
		const res = await postConnect(params(), "allow");
		expect(res.status).toBe(303);
		const loc = new URL(res.headers.get("Location")!);
		expect(loc.origin + loc.pathname).toBe(REDIRECT);
		expect(loc.searchParams.get("state")).toBe("state-0123456789abcdef");
		return loc.searchParams.get("code")!;
	}

	it("sends signed-out users to sign-in, keeping the query", async () => {
		const p = params();
		const res = await getConnect(p, false);
		expect(res.status).toBe(303);
		expect(res.headers.get("Location")).toBe(
			`/auth/login?return_to=${encodeURIComponent(`/app/connect?${p.toString()}`)}`,
		);
	});

	it("shows a consent page that may post back to the loopback origin", async () => {
		const res = await getConnect(params());
		expect(res.status).toBe(200);
		const body = await res.text();
		expect(body).toContain("DESK-PC");
		expect(body).toContain("one@example.com");
		expect(res.headers.get("Content-Security-Policy")).toContain(
			"form-action 'self' https://auth.cubityfir.st http://127.0.0.1:53124",
		);
	});

	it.each([
		["redirect_uri", "http://localhost:53124/callback"],
		["redirect_uri", "http://127.0.0.1:80/callback"],
		["redirect_uri", "http://127.0.0.1:53124/other"],
		["redirect_uri", "https://evil.example/callback"],
		["code_challenge_method", "plain"],
		["code_challenge", "short"],
		["state", "short"],
		["device_id", "not-a-uuid"],
	])("rejects %s=%s without redirecting", async (k, v) => {
		const res = await getConnect(params({ [k]: v }));
		expect(res.status).toBe(400);
		expect(res.headers.get("Location")).toBeNull();
		const post = await postConnect(params({ [k]: v }), "allow");
		expect(post.status).toBe(400);
		expect(post.headers.get("Location")).toBeNull();
	});

	it("refuses a cross-site Allow", async () => {
		expect((await postConnect(params(), "allow", "https://evil.example")).status).toBe(403);
	});

	it("returns access_denied on Cancel", async () => {
		const res = await postConnect(params(), "cancel");
		const loc = new URL(res.headers.get("Location")!);
		expect(loc.searchParams.get("error")).toBe("access_denied");
		expect(loc.searchParams.get("state")).toBe("state-0123456789abcdef");
		expect(loc.searchParams.get("code")).toBeNull();
	});

	it("exchanges a code once for a working, revocable upload token", async () => {
		const code = await allow();
		const res = await exchange({ code, code_verifier: VERIFIER, redirect_uri: REDIRECT });
		expect(res.status).toBe(200);
		const out = (await res.json()) as Record<string, string>;
		expect(out).toMatchObject({ label: "DESK-PC", email: "one@example.com", name: "User One" });
		expect(out).toHaveProperty("picture", null);
		expect(out.token).toMatch(/^kp_[A-Za-z0-9_-]{43}$/);
		expect((await ingest(out.token, batch())).status).toBe(200);

		const again = await exchange({ code, code_verifier: VERIFIER, redirect_uri: REDIRECT });
		expect(again.status).toBe(400);
		expect(await again.json()).toEqual({ error: "invalid_grant" });

		// Reconnecting the same install replaces its previous token.
		const code2 = await allow();
		const res2 = await exchange({ code: code2, code_verifier: VERIFIER, redirect_uri: REDIRECT });
		const out2 = (await res2.json()) as Record<string, string>;
		expect((await ingest(out.token, batch())).status).toBe(401);
		expect((await ingest(out2.token, batch())).status).toBe(200);
		const live = await env.DB.prepare(
			"SELECT count(*) n FROM upload_tokens WHERE user_sub = ? AND device_id = ? AND revoked_at IS NULL",
		)
			.bind(SUB, "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
			.first("n");
		expect(live).toBe(1);
	});

	it("burns the code on a wrong verifier or redirect_uri", async () => {
		const code = await allow();
		expect(
			await (
				await exchange({ code, code_verifier: "x".repeat(43), redirect_uri: REDIRECT })
			).json(),
		).toEqual({ error: "invalid_grant" });
		expect((await exchange({ code, code_verifier: VERIFIER, redirect_uri: REDIRECT })).status).toBe(
			400,
		);

		const code2 = await allow();
		expect(
			await (
				await exchange({
					code: code2,
					code_verifier: VERIFIER,
					redirect_uri: "http://127.0.0.1:9999/callback",
				})
			).json(),
		).toEqual({ error: "invalid_grant" });
		expect(
			(await exchange({ code: code2, code_verifier: VERIFIER, redirect_uri: REDIRECT })).status,
		).toBe(400);
	});

	it("rejects expired codes", async () => {
		const code = await allow();
		await env.DB.prepare("UPDATE app_codes SET expires_at = 0").run();
		expect(
			await (await exchange({ code, code_verifier: VERIFIER, redirect_uri: REDIRECT })).json(),
		).toEqual({ error: "invalid_grant" });
	});

	it("rejects malformed token requests", async () => {
		expect(await (await exchange("{nope")).json()).toEqual({ error: "invalid_request" });
		expect(await (await exchange({ code: "x" })).json()).toEqual({ error: "invalid_request" });
		expect(
			await (await exchange({ code: "x", code_verifier: "short", redirect_uri: REDIRECT })).json(),
		).toEqual({ error: "invalid_request" });
		expect(
			(await exchange({ code: "unknown", code_verifier: VERIFIER, redirect_uri: REDIRECT })).status,
		).toBe(400);
	});
});

describe("public profiles", () => {
	const YESTERDAY = new Date(Date.now() - 86_400_000).toISOString().slice(0, 10);
	const TODAY = new Date().toISOString().slice(0, 10);

	// Splits a key total across three keys; KeyQ is 4,321 whenever the total allows.
	const spread = (total: number) => {
		const q = Math.min(4321, Math.round(total * 0.1));
		return { KeyE: Math.round(total * 0.6), KeyQ: q, Space: Math.round(total * 0.4) - q };
	};

	async function makeUser(
		sub: string,
		opts: { handle?: string; visibility?: string; keys?: number } = {},
	) {
		const cookie = `sess-${crypto.randomUUID()}`;
		await env.DB.batch([
			env.DB.prepare(
				"INSERT INTO users (sub, email, name, created_at, last_login_at, handle, profile_visibility) VALUES (?, ?, 'Secret Name', 0, 0, ?, ?)",
			).bind(sub, `${sub}@example.com`, opts.handle ?? null, opts.visibility ?? "private"),
			env.DB.prepare(
				"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, 'x', ?, ?)",
			).bind(await sha256(cookie), sub, Date.now(), Date.now() + 600_000),
			env.DB.prepare(
				"INSERT INTO devices (user_sub, device_id, name, app_version, first_seen_at, last_seen_at, keys_total, batches) VALUES (?, 'dev-1', 'SECRET-PC', '9.9.9', 0, 0, 1, 1)",
			).bind(sub),
			env.DB.prepare(
				"INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px) VALUES (?, 'dev-1', ?, 123456, 2345, 678, 999999)",
			).bind(sub, YESTERDAY),
			env.DB.prepare(
				"INSERT INTO daily (user_sub, device_id, day, keys, clicks, scroll, distance_px) VALUES (?, 'dev-1', ?, 777, 7, 7, 7)",
			).bind(sub, TODAY),
			env.DB.prepare(
				"INSERT INTO key_totals (user_sub, device_id, code, count) SELECT ?1, 'dev-1', j.key, j.value FROM json_each(?2) j WHERE true",
			).bind(sub, JSON.stringify(spread(opts.keys ?? 50_000))),
		]);
		const headers = (extra: Record<string, string> = {}) => ({
			Cookie: `__Host-kp_session=${cookie}`,
			...extra,
		});
		const save = (fields: Record<string, string>, origin = ORIGIN) =>
			exports.default.fetch(`${ORIGIN}/account/profile`, {
				method: "POST",
				headers: headers({ Origin: origin, "Content-Type": "application/x-www-form-urlencoded" }),
				body: new URLSearchParams(fields),
				redirect: "manual",
			});
		return { save, headers };
	}
	const view = (handle: string) => exports.default.fetch(`${ORIGIN}/@${handle}`);
	const settings = (sub: string) =>
		env.DB.prepare("SELECT handle, profile_visibility, handle_changed_at FROM users WHERE sub = ?")
			.bind(sub)
			.first<{
				handle: string | null;
				profile_visibility: string;
				handle_changed_at: number | null;
			}>();

	it("gives private, unknown and invalid handles the same noindex 404", async () => {
		await makeUser("pub-private", { handle: "quiet_one", visibility: "private" });
		const responses = await Promise.all([
			view("quiet_one"),
			view("nobody_here"),
			view("x"),
			view("Bad-Handle"),
		]);
		const bodies = await Promise.all(responses.map((r) => r.text()));
		for (const r of responses) {
			expect(r.status).toBe(404);
			expect(r.headers.get("X-Robots-Tag")).toBe("noindex, nofollow");
		}
		expect(new Set(bodies).size).toBe(1);
	});

	it("shows only rounded live all-time totals at the counts level", async () => {
		await makeUser("pub-counts", { handle: "counter", visibility: "counts" });
		const res = await view("Counter"); // case-insensitive
		expect(res.status).toBe(200);
		expect(res.headers.get("X-Robots-Tag")).toBe("noindex, nofollow");
		expect(res.headers.get("Cache-Control")).toBe("no-store");
		const body = await res.text();
		expect(body).toContain(
			'<link rel="canonical" href="https://keypulse.cubityfir.st/@counter" />',
		);
		expect(body).toContain("124.2K"); // includes today, compact
		expect(body).toContain("2.4K"); // 2,352 clicks
		expect(body).toContain(">690<"); // 685 scroll notches
		expect([0, 7, 100, 893, 4217, 9999].map(rounded)).toEqual([
			"0",
			"under 100",
			"100",
			"890",
			"4.2K",
			"10K",
		]);
		expect(body).toContain("231 m"); // 1,000,006 px of mouse travel at 110 PPI
		expect(body).not.toContain(" px");
		for (const secret of [
			"SECRET-PC",
			"Secret Name",
			"pub-counts@example.com",
			"pub-counts",
			"9.9.9",
			"123,456",
			"124,233",
			"4,321",
			"4321",
			"1000006",
			"1,000,006",
		]) {
			expect(body).not.toContain(secret);
		}
		expect(body).not.toContain('class="kb"');
		expect(body).not.toContain("Sign out");
	});

	it("opens links with an encoded @ or a trailing slash", async () => {
		await makeUser("pub-links", { handle: "linked", visibility: "counts" });
		for (const path of ["/%40linked", "/@linked/"])
			expect((await exports.default.fetch(ORIGIN + path)).status).toBe(200);
	});

	it("shows a shading-only heatmap with no exact values", async () => {
		await makeUser("pub-heat", { handle: "heater", visibility: "heatmap" });
		const body = await (await view("heater")).text();
		expect(body).toContain('class="kb"');
		expect(body).not.toContain("data-tip");
		expect(body).not.toContain("Show as table");
		expect(body).not.toContain("% of keys");
		for (const n of ["30000", "30,000", "15679", "15,679", "4321", "4,321"])
			expect(body).not.toContain(n);
		expect(body).toMatch(/aria-label="E: high usage"/);
		for (const m of body.matchAll(/fill-opacity="([0-9.]+)"/g))
			expect(m[1]).toMatch(/^\d\.\d{1,2}$/);
	});

	it("hides the heatmap below the 10,000-key floor", async () => {
		await makeUser("pub-tiny", { handle: "tiny", visibility: "heatmap", keys: 9_999 });
		const body = await (await view("tiny")).text();
		expect(body).toContain("Not enough data yet");
		expect(body).not.toContain('class="kb"');

		await makeUser("pub-floor", { handle: "at_floor", visibility: "heatmap", keys: 10_000 });
		const atFloor = await (await view("at_floor")).text();
		expect(atFloor).toContain('class="kb"');
		expect(atFloor).not.toContain("Not enough data yet");
	});

	it("404s for suspended and disabled accounts", async () => {
		await makeUser("susp-a", { handle: "suspended_a", visibility: "counts" });
		await makeUser("dis-a", { handle: "disabled_a", visibility: "counts" });
		expect((await view("suspended_a")).status).toBe(404);
		expect((await view("disabled_a")).status).toBe(404);
	});

	it("refuses cross-origin saves", async () => {
		const u = await makeUser("pub-xo");
		expect(
			(await u.save({ handle: "xo_user", visibility: "counts" }, "https://evil.example")).status,
		).toBe(403);
		expect((await settings("pub-xo"))?.handle).toBeNull();
	});

	it("validates, lowercases and de-duplicates handles", async () => {
		const a = await makeUser("pub-a");
		const b = await makeUser("pub-b");
		let res = await a.save({ handle: "Alice_01", visibility: "counts" });
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await settings("pub-a")).toMatchObject({
			handle: "alice_01",
			profile_visibility: "counts",
		});

		res = await b.save({ handle: "ALICE_01", visibility: "counts" });
		expect(res.headers.get("Location")).toBe("/account?profile=taken#profile");
		for (const [h, code] of [
			["ad", "invalid"],
			["has space", "invalid"],
			["a".repeat(31), "invalid"],
			["Admin", "reserved"],
			["keypulse", "reserved"],
		]) {
			res = await b.save({ handle: h, visibility: "counts" });
			expect(res.headers.get("Location")).toBe(`/account?profile=${code}#profile`);
		}
		res = await b.save({ handle: "", visibility: "heatmap" });
		expect(res.headers.get("Location")).toBe("/account?profile=required#profile");
		res = await b.save({ handle: "bob", visibility: "everyone" });
		expect(res.headers.get("Location")).toBe("/account?profile=visibility#profile");
		expect(await settings("pub-b")).toMatchObject({ handle: null, profile_visibility: "private" });
	});

	it("allows one rename per day and always allows going private", async () => {
		const u = await makeUser("pub-r");
		expect(
			(await u.save({ handle: "first_name", visibility: "counts" })).headers.get("Location"),
		).toContain("saved");
		expect(
			(await u.save({ handle: "second_name", visibility: "counts" })).headers.get("Location"),
		).toContain("saved"); // first rename
		expect((await settings("pub-r"))?.handle_changed_at).toBeGreaterThan(0);
		expect(
			(await u.save({ handle: "third_name", visibility: "counts" })).headers.get("Location"),
		).toBe("/account?profile=cooldown#profile");
		expect((await view("first_name")).status).toBe(404); // old handle freed, no redirect
		expect((await view("second_name")).status).toBe(200);

		// Going private with a bad handle in the field still goes private.
		const res = await u.save({ handle: "!!bad!!", visibility: "private" });
		expect(res.headers.get("Location")).toBe(
			"/account?profile=private_kept&detail=invalid#profile",
		);
		expect(await settings("pub-r")).toMatchObject({
			handle: "second_name",
			profile_visibility: "private",
		});
		expect((await view("second_name")).status).toBe(404);
	});

	it("only changes the signed-in user's own settings", async () => {
		const a = await makeUser("pub-own-a", { handle: "own_a", visibility: "counts" });
		await makeUser("pub-own-b", { handle: "own_b", visibility: "counts" });
		await a.save({ handle: "own_a", visibility: "private", sub: "pub-own-b" } as Record<
			string,
			string
		>);
		expect(await settings("pub-own-a")).toMatchObject({ profile_visibility: "private" });
		expect(await settings("pub-own-b")).toMatchObject({
			handle: "own_b",
			profile_visibility: "counts",
		});
	});

	it("saves the keyboard layout and draws the dashboard and public heatmap with it", async () => {
		const u = await makeUser("pub-kb", { handle: "kb_user", visibility: "heatmap" });
		const layout = () =>
			env.DB.prepare(
				"SELECT keyboard_shape, keyboard_size, keyboard_legend FROM users WHERE sub = ?",
			)
				.bind("pub-kb")
				.first();
		const saved = (shape: string, size: string, legend: string) => ({
			keyboard_shape: shape,
			keyboard_size: size,
			keyboard_legend: legend,
		});
		expect(await layout()).toEqual(saved("ansi", "full", "qwerty"));

		let res = await u.save({
			handle: "kb_user",
			visibility: "heatmap",
			keyboard_shape: "iso_split",
			keyboard_size: "tkl",
			keyboard_legend: "dvorak",
		});
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await layout()).toEqual(saved("iso_split", "tkl", "dvorak"));

		// Physical KeyE is "." on Dvorak; ISO Enter is drawn as an L-shaped path; Space is split.
		const pub = await (await view("kb_user")).text();
		expect(pub).toMatch(/data-code="KeyE" role="img" aria-label="\.: high usage"/);
		expect(pub).toContain('data-code="IntlBackslash"');
		expect(pub).toMatch(/data-code="Enter"[^>]*>\s*<path class="base"/);
		expect(pub.match(/data-code="Space"/g)).toHaveLength(2);
		expect(pub.match(/aria-label="Space: /g)).toHaveLength(1); // the second half is aria-hidden
		// TKL: no numpad, and the board ends after the navigation cluster.
		expect(pub).not.toMatch(/data-code="(NumLock|Numpad)/);
		expect(pub).toContain('data-code="PageDown"');

		const dash = await exports.default.fetch(`${ORIGIN}/`, { headers: u.headers() });
		const dashBody = await dash.text();
		expect(dashBody).toMatch(/data-code="KeyE" tabindex="0" role="img" aria-label="\.: 30,000"/);
		expect(dashBody).toContain('data-code="IntlBackslash"');
		expect(dashBody.match(/data-tip="Space\|[^"]*"/g)).toHaveLength(2); // both Space halves
		expect(dashBody).not.toMatch(/data-code="(NumLock|Numpad)/);

		const account = await (
			await exports.default.fetch(`${ORIGIN}/account`, { headers: u.headers() })
		).text();
		expect(account).toMatch(/<option\s+value="iso_split"\s+selected\s*>/);
		expect(account).toMatch(/<option\s+value="dvorak"\s+selected\s*>/);
		expect(account).toMatch(/<option\s+value="tkl"\s+selected\s*>/);
		// The preview carries every shape and size (only the saved pair visible) and every legend's
		// labels, so app.js can follow the pickers before Save.
		expect(account).toMatch(/data-shape="iso_split"\s+data-size="tkl"\s*>/);
		for (const shape of Object.keys(SHAPES))
			for (const size of Object.keys(SIZES))
				if (shape !== "iso_split" || size !== "tkl")
					expect(account).toMatch(
						new RegExp(`data-shape="${shape}"\\s+data-size="${size}"\\s+hidden`),
					);
		const legends = JSON.parse(
			account
				.match(/data-legends="([^"]*)"/)![1]
				.replaceAll("&quot;", '"')
				.replaceAll("&amp;", "&")
				.replaceAll("&#39;", "'")
				.replaceAll("&lt;", "<")
				.replaceAll("&gt;", ">"),
		);
		expect(legends.colemak.ansi.KeyE).toBe("F");
		expect(legends.azerty.iso.IntlBackslash).toBe("<");
		expect(legends.qwerty.ansi.Backslash).toBe("\\");
		expect(legends.qwerty.iso.Backslash).toBe("#");

		// Unknown values are refused without touching anything; a form without the fields keeps them.
		res = await u.save({ handle: "kb_user", visibility: "counts", keyboard_shape: "hhkb" });
		expect(res.headers.get("Location")).toBe("/account?profile=keyboard#profile");
		res = await u.save({ handle: "kb_user", visibility: "counts", keyboard_size: "60" });
		expect(res.headers.get("Location")).toBe("/account?profile=keyboard#profile");
		expect(await settings("pub-kb")).toMatchObject({ profile_visibility: "heatmap" });
		res = await u.save({ handle: "kb_user", visibility: "heatmap" });
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await layout()).toEqual(saved("iso_split", "tkl", "dvorak"));

		// Going private with a bad handle still saves the layout.
		res = await u.save({
			handle: "!!",
			visibility: "private",
			keyboard_shape: "ansi",
			keyboard_size: "full",
			keyboard_legend: "colemak",
		});
		expect(res.headers.get("Location")).toBe(
			"/account?profile=private_kept&detail=invalid#profile",
		);
		expect(await layout()).toEqual(saved("ansi", "full", "colemak"));

		// Going private works even with a bad layout, which is then left as it was.
		await u.save({ handle: "kb_user", visibility: "heatmap" });
		res = await u.save({ handle: "kb_user", visibility: "private", keyboard_legend: "nope" });
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await settings("pub-kb")).toMatchObject({ profile_visibility: "private" });
		expect(await layout()).toEqual(saved("ansi", "full", "colemak"));

		// A field left out keeps whatever is stored now, not what the request first read.
		res = await u.save({ handle: "kb_user", visibility: "private", keyboard_legend: "qwertz" });
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await layout()).toEqual(saved("ansi", "full", "qwertz"));
		res = await u.save({ handle: "kb_user", visibility: "private", keyboard_size: "tkl" });
		expect(res.headers.get("Location")).toBe("/account?profile=saved#profile");
		expect(await layout()).toEqual(saved("ansi", "tkl", "qwertz"));
	});

	it("shows the profile panel on /account", async () => {
		const u = await makeUser("pub-panel", { handle: "panel_user", visibility: "heatmap" });
		const res = await exports.default.fetch(`${ORIGIN}/account?profile=saved`, {
			headers: u.headers(),
		});
		const body = await res.text();
		expect(body).toContain("Public profile");
		expect(body).toContain('value="panel_user"');
		expect(body).toContain('href="https://keypulse.cubityfir.st/@panel_user"');
		expect(body).toContain("Profile settings saved.");
	});
});

describe("app tracking", () => {
	async function appUser(sub: string) {
		const token = await seedUser(sub);
		const cookie = `sess-${crypto.randomUUID()}`;
		await env.DB.prepare(
			"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, 'x', ?, ?)",
		)
			.bind(await sha256(cookie), sub, Date.now(), Date.now() + 600_000)
			.run();
		const get = (path: string) =>
			exports.default.fetch(`${ORIGIN}${path}`, {
				headers: { Cookie: `__Host-kp_session=${cookie}` },
				redirect: "manual",
			});
		const post = (path: string, origin = ORIGIN, body = "") =>
			exports.default.fetch(`${ORIGIN}${path}`, {
				method: "POST",
				headers: {
					Cookie: `__Host-kp_session=${cookie}`,
					Origin: origin,
					"Content-Type": "application/x-www-form-urlencoded",
				},
				body,
				redirect: "manual",
			});
		return { token, get, post };
	}
	const recent = (apps: unknown) =>
		batch({ started_at: Date.now() - 3600_000, ended_at: Date.now() - 60_000, apps });
	const appRows = (sub: string) =>
		env.DB.prepare(
			"SELECT app, sum(keys) keys FROM app_daily WHERE user_sub = ? GROUP BY app ORDER BY app",
		)
			.bind(sub)
			.all()
			.then((r) => r.results);

	it("stores normalised per-app counts once, and nothing for batches without them", async () => {
		const u = await appUser("pub-apps-store");
		const plain = batch();
		expect((await ingest(u.token, plain)).status).toBe(200);
		expect(
			await env.DB.prepare("SELECT apps FROM batches WHERE id = ?").bind(plain.id).first("apps"),
		).toBeNull();
		expect(await appRows("pub-apps-store")).toEqual([]);

		const b = recent({
			"C:\\Program Files\\Microsoft VS Code\\Code.exe": 5,
			"code.exe": 2,
			"Slack.exe\n": 1,
			"": 1,
			"zero.exe": 0,
		});
		expect((await ingest(u.token, b)).status).toBe(200);
		expect(await (await ingest(u.token, b)).json()).toEqual({ ok: true, duplicate: true });
		expect(await appRows("pub-apps-store")).toEqual([
			{ app: "code.exe", keys: 7 },
			{ app: "slack.exe", keys: 1 },
			{ app: "unknown", keys: 1 },
		]);
		const stored = await env.DB.prepare("SELECT apps FROM batches WHERE id = ?")
			.bind(b.id)
			.first<string>("apps");
		expect(JSON.parse(stored ?? "null")).toEqual({ "code.exe": 7, "slack.exe": 1, unknown: 1 });
	});

	it("validates apps and folds anything past 100 apps into (other)", async () => {
		const u = await appUser("pub-apps-many");
		expect((await ingest(u.token, recent([]))).status).toBe(400);
		expect((await ingest(u.token, recent("code.exe"))).status).toBe(400);
		expect((await ingest(u.token, recent({ "a.exe": -1 }))).status).toBe(400);
		expect((await ingest(u.token, recent(null))).status).toBe(200);

		const many = Object.fromEntries(Array.from({ length: 105 }, (_, i) => [`app${i}.exe`, i + 1]));
		expect((await ingest(u.token, recent(many))).status).toBe(200);
		const rows = (await appRows("pub-apps-many")) as Array<{ app: string; keys: number }>;
		expect(rows).toHaveLength(101);
		expect(rows.find((r) => r.app === "(other)")?.keys).toBe(1 + 2 + 3 + 4 + 5);
		expect(rows.some((r) => r.app === "app0.exe")).toBe(false);
	});

	it("shows apps on the owner's dashboard, and explains the setting when there are none", async () => {
		const u = await appUser("pub-apps-dash");
		await ingest(u.token, recent(null));
		const before = await (await u.get("/")).text();
		expect(before).toContain("Apps you type in");
		expect(before).toContain("Track which apps you type in");
		expect(before).not.toContain('class="apps"');

		await ingest(u.token, recent({ "code.exe": 300, "chrome.exe": 100, "mystery.exe": 1 }));
		const after = await (await u.get("/")).text();
		expect(after).toContain('class="apps"');
		expect(after).toContain("VS Code");
		expect(after).toContain('data-tip="VS Code|300 keys|74.8% of tracked keys · code.exe"');
		expect(after).toContain("mystery");
		// Another user's apps never show up.
		expect(after).not.toContain("slack");
	});

	it("never shows apps on the public profile", async () => {
		const u = await appUser("pub-apps-public");
		await ingest(u.token, recent({ "code.exe": 9 }));
		await env.DB.prepare(
			"UPDATE users SET handle = 'app_typist', profile_visibility = 'heatmap' WHERE sub = ?",
		)
			.bind("pub-apps-public")
			.run();
		const res = await exports.default.fetch(`${ORIGIN}/@app_typist`);
		expect(res.status).toBe(200);
		const body = await res.text();
		for (const s of ["code.exe", "VS Code", "Apps you type in"]) expect(body).not.toContain(s);
	});

	it("deletes app history on request, keeping every other count", async () => {
		const u = await appUser("pub-apps-delete");
		await ingest(u.token, recent({ "code.exe": 9 }));
		expect(await (await u.get("/account")).text()).toContain("Delete app history");

		expect((await u.post("/account/apps/delete", "https://evil.example")).status).toBe(403);
		expect(await appRows("pub-apps-delete")).toHaveLength(1);

		const res = await u.post("/account/apps/delete");
		expect(res.status).toBe(303);
		expect(res.headers.get("Location")).toBe("/account?apps=deleted#apps");
		expect(await appRows("pub-apps-delete")).toEqual([]);
		expect(
			await env.DB.prepare("SELECT count(*) n FROM batches WHERE user_sub = ? AND apps IS NOT NULL")
				.bind("pub-apps-delete")
				.first("n"),
		).toBe(0);
		expect(
			await env.DB.prepare("SELECT sum(keys) n FROM daily WHERE user_sub = ?")
				.bind("pub-apps-delete")
				.first("n"),
		).toBe(15);
		const page = await (await u.get("/account?apps=deleted")).text();
		expect(page).toContain("App history deleted.");
		expect(page).toContain("No app data stored.");
	});

	it("clears all uploaded data only with the typed confirmation, keeping the account", async () => {
		const sub = "pub-clear-all";
		const u = await appUser(sub);
		await ingest(u.token, recent({ "code.exe": 9 }));
		const count = async (table: string) =>
			env.DB.prepare(`SELECT count(*) n FROM ${table} WHERE user_sub = ?`).bind(sub).first("n");
		const tables = ["batches", "devices", "key_totals", "daily", "app_daily"];
		for (const t of tables) expect(await count(t)).toBeGreaterThan(0);
		const before = await (await u.get("/account")).text();
		expect(before).toContain("Danger zone");
		expect(before).toContain('action="/account/data/delete"');

		expect(
			(await u.post("/account/data/delete", "https://evil.example", "confirm=delete")).status,
		).toBe(403);
		const wrong = await u.post("/account/data/delete", ORIGIN, "confirm=nope");
		expect(wrong.headers.get("Location")).toBe("/account?data=confirm#danger");
		const empty = await u.post("/account/data/delete");
		expect(empty.headers.get("Location")).toBe("/account?data=confirm#danger");
		for (const t of tables) expect(await count(t)).toBeGreaterThan(0);
		expect(await (await u.get("/account?data=confirm")).text()).toContain("Nothing was deleted.");

		const res = await u.post("/account/data/delete", ORIGIN, "confirm=%20DELETE%20");
		expect(res.status).toBe(303);
		expect(res.headers.get("Location")).toBe("/account?data=cleared#danger");
		for (const t of tables) expect(await count(t)).toBe(0);
		expect(await count("upload_tokens")).toBe(1);
		expect(
			await env.DB.prepare("SELECT count(*) n FROM users WHERE sub = ?").bind(sub).first("n"),
		).toBe(1);

		const after = await (await u.get("/account?data=cleared")).text();
		expect(after).toContain("All your data was deleted.");
		expect(after).toContain("No uploaded data stored.");

		// The same token keeps working and starts a fresh history.
		expect((await ingest(u.token, recent({}))).status).toBe(200);
		expect(await count("daily")).toBe(1);
	});
});

describe("GET /v1/me and POST /v1/token/revoke", () => {
	async function userWithToken(
		sub: string,
		fields: { name?: string; email?: string; picture?: string | null },
	) {
		const token = `kp_me_${crypto.randomUUID()}`;
		await env.DB.batch([
			env.DB.prepare(
				"INSERT INTO users (sub, name, email, picture, created_at, last_login_at) VALUES (?, ?, ?, ?, 0, 0)",
			).bind(sub, fields.name ?? null, fields.email ?? null, fields.picture ?? null),
			env.DB.prepare(
				"INSERT INTO upload_tokens (id, user_sub, label, token_hash, hint, created_at) VALUES (?, ?, 'Laptop', ?, 'xxxx', 0)",
			).bind(crypto.randomUUID(), sub, await sha256(token)),
		]);
		return token;
	}
	const me = (token?: string) =>
		exports.default.fetch(`${ORIGIN}/v1/me`, {
			headers: token ? { Authorization: `Bearer ${token}` } : {},
		});

	it("rejects missing, unknown and revoked tokens", async () => {
		expect((await me()).status).toBe(401);
		expect((await me("kp_nope")).status).toBe(401);
		const t = await userWithToken("me-revoked", { name: "R" });
		await env.DB.prepare(
			"UPDATE upload_tokens SET revoked_at = 1 WHERE user_sub = 'me-revoked'",
		).run();
		expect((await me(t)).status).toBe(401);
	});

	it("returns the stored identity and token label", async () => {
		const t = await userWithToken("me-stored", {
			name: "Stored Name",
			email: "s@example.com",
			picture: "https://cdn.example/a.png",
		});
		const res = await me(t);
		expect(res.status).toBe(200);
		expect(res.headers.get("Cache-Control")).toBe("no-store");
		expect(await res.json()).toEqual({
			name: "Stored Name",
			email: "s@example.com",
			picture: "https://cdn.example/a.png",
			token_label: "Laptop",
		});
	});

	it("prefers the provider's current profile and remembers it", async () => {
		const t = await userWithToken("me-fresh", {
			name: "Old",
			email: "old@example.com",
			picture: null,
		});
		expect(await (await me(t)).json()).toEqual({
			name: "Fresh Name",
			email: "fresh@example.com",
			picture: "https://auth.cubityfir.st/avatars/me-fresh?v=2",
			token_label: "Laptop",
		});
		expect(
			await env.DB.prepare("SELECT name FROM users WHERE sub = 'me-fresh'").first("name"),
		).toBe("Fresh Name");
	});

	it("only passes through https picture URLs", async () => {
		const t1 = await userWithToken("me-http", { name: "H" });
		expect(((await (await me(t1)).json()) as { picture: unknown }).picture).toBeNull();
		const t2 = await userWithToken("me-data", { name: "D", picture: "data:image/png;base64,AAAA" });
		expect(((await (await me(t2)).json()) as { picture: unknown }).picture).toBeNull();
	});

	const revoke = (token?: string) =>
		exports.default.fetch(`${ORIGIN}/v1/token/revoke`, {
			method: "POST",
			headers: token ? { Authorization: `Bearer ${token}` } : {},
		});

	it("revokes only the token presented, once", async () => {
		const t = await userWithToken("me-signout", { name: "S" });
		const other = `kp_me_${crypto.randomUUID()}`;
		await env.DB.prepare(
			"INSERT INTO upload_tokens (id, user_sub, label, token_hash, hint, created_at) VALUES (?, 'me-signout', 'Desktop', ?, 'yyyy', 0)",
		)
			.bind(crypto.randomUUID(), await sha256(other))
			.run();

		const res = await revoke(t);
		expect(res.status).toBe(204);
		expect(res.headers.get("Cache-Control")).toBe("no-store");
		expect(await res.text()).toBe("");
		expect((await me(t)).status).toBe(401);
		expect((await me(other)).status).toBe(200);

		const again = await revoke(t);
		expect(again.status).toBe(401);
		expect(again.headers.get("Cache-Control")).toBe("no-store");
		expect(again.headers.get("WWW-Authenticate")).toBe('Bearer realm="keypulse"');
	});

	it("rejects missing and unknown tokens and other methods", async () => {
		expect((await revoke()).status).toBe(401);
		expect((await revoke("kp_nope")).status).toBe(401);
		expect((await revoke("not-a-kp-token")).status).toBe(401);
		const get = await exports.default.fetch(`${ORIGIN}/v1/token/revoke`);
		expect(get.status).toBe(405);
	});
});

describe("keyboard layouts", () => {
	const shapes = Object.keys(SHAPES) as Array<keyof typeof SHAPES>;
	const sizes = Object.keys(SIZES) as Array<keyof typeof SIZES>;
	const legends = Object.keys(LEGENDS) as Array<keyof typeof LEGENDS>;
	const NUMPAD_KEYS = 17;
	// Keys left on each size of an ANSI board (ISO adds one): 104 full-size, 84 at 75%, and so on.
	const KEYS: Record<keyof typeof SIZES, number> = {
		full: 104,
		tkl: 104 - NUMPAD_KEYS,
		seventy_five: 84,
		sixty_five: 68,
		sixty: 61,
	};
	const WIDTH: Record<keyof typeof SIZES, number> = {
		full: 22.5,
		tkl: 18.25,
		seventy_five: 16,
		sixty_five: 16,
		sixty: 15,
	};

	it("draws every key once (Space once per half on split boards), inside the board", () => {
		for (const shape of shapes)
			for (const size of sizes)
				for (const legend of legends) {
					const b = board({ shape, size, legend });
					const codes = b.caps.map((c) => c.code);
					const iso = shape.startsWith("iso");
					const isSplit = shape.endsWith("_split");
					const unique = KEYS[size] + (iso ? 1 : 0);
					expect(codes.length).toBe(unique + (isSplit ? 1 : 0));
					expect(new Set(codes).size).toBe(unique);
					expect(codes.some(isNumpad)).toBe(size === "full");
					// Plus the gap on split boards.
					expect(b.width).toBe(WIDTH[size] + (isSplit ? 1 : 0));
					expect(b.height).toBe(size === "sixty_five" || size === "sixty" ? 5 : 6.25);
					for (const c of codes) expect(KNOWN_CODES.has(c)).toBe(true);
					for (const c of b.caps) {
						expect(c.x).toBeGreaterThanOrEqual(0);
						expect(c.x + c.w).toBeLessThanOrEqual(b.width);
						expect(c.y + c.h).toBeLessThanOrEqual(b.height);
					}
					// No two keys overlap. ISO Enter is checked as its two rectangles.
					const boxes = b.caps.flatMap((c) =>
						c.notch
							? [
									{ ...c, h: 1 },
									{ ...c, x: c.x + c.notch, y: c.y + 1, w: c.w - c.notch, h: c.h - 1 },
								]
							: [c],
					);
					for (const [i, a] of boxes.entries())
						for (const z of boxes.slice(i + 1)) {
							const overlap =
								a.x < z.x + z.w - 1e-9 &&
								z.x < a.x + a.w - 1e-9 &&
								a.y < z.y + z.h - 1e-9 &&
								z.y < a.y + a.h - 1e-9;
							if (overlap) expect(`${a.code} overlaps ${z.code} in ${shape} ${size}`).toBe("");
						}
				}
	});

	it("keeps every other key in place on a TKL board", () => {
		for (const shape of shapes) {
			const fullCaps = board({ shape, size: "full", legend: "qwerty" }).caps;
			const tklCaps = board({ shape, size: "tkl", legend: "qwerty" }).caps;
			expect(tklCaps).toEqual(fullCaps.filter((c) => !isNumpad(c.code)));
		}
	});

	it("folds the arrows and a few navigation keys in beside the main block on compact boards", () => {
		const at = (size: keyof typeof SIZES, code: string) => {
			const c = board({ shape: "ansi", size, legend: "qwerty" }).caps.find((c) => c.code === code);
			return c && [c.x, c.y, c.w];
		};
		expect(at("seventy_five", "F1")).toEqual([1, 0, 1]);
		expect(at("seventy_five", "Delete")).toEqual([15, 0, 1]);
		expect(at("seventy_five", "ArrowUp")).toEqual([14, 4.25, 1]);
		expect(at("seventy_five", "ScrollLock")).toBeUndefined();
		// No function row: Escape takes Backquote's place and everything moves up a row.
		expect(at("sixty_five", "Escape")).toEqual([0, 0, 1]);
		expect(at("sixty_five", "Delete")).toEqual([15, 0, 1]);
		expect(at("sixty_five", "ArrowRight")).toEqual([15, 4, 1]);
		expect(at("sixty_five", "Backquote")).toBeUndefined();
		expect(at("sixty", "ShiftRight")).toEqual([12.25, 3, 2.75]);
		expect(at("sixty", "ArrowUp")).toBeUndefined();
		expect(at("sixty", "F5")).toBeUndefined();
	});

	it("labels keys by legend and keeps physical codes", () => {
		const label = (
			legend: keyof typeof LEGENDS,
			code: string,
			shape: keyof typeof SHAPES = "ansi",
		) => board({ shape, size: "full", legend }).caps.find((c) => c.code === code)?.label;
		expect(label("qwerty", "KeyQ")).toBe("Q");
		expect(label("dvorak", "KeyQ")).toBe("'");
		expect(label("dvorak", "KeyS")).toBe("O");
		expect(label("colemak", "KeyE")).toBe("F");
		expect(label("azerty", "KeyQ")).toBe("A");
		expect(label("qwertz", "KeyY")).toBe("Z");
		expect(label("azerty", "Digit2")).toBe("é");
		expect(label("qwerty", "Backslash", "iso")).toBe("#");
		expect(label("dvorak", "Backslash", "iso")).toBe("\\");
		expect(label("colemak", "Backslash", "iso_split")).toBe("\\");
		expect(label("qwertz", "IntlBackslash", "iso")).toBe("<");
	});

	it("renders ISO Enter as one closed path in every layer", () => {
		const svg = String(
			keyboardSvg(new Map([["Enter", 5]]), {
				layout: { shape: "iso", size: "full", legend: "qwerty" },
			}),
		);
		const enter = /<g class="[^"]*" data-code="Enter"[\s\S]*?<\/g>/.exec(svg)?.[0] ?? "";
		expect(enter.match(/<path class="(base|heat|rim)" d="M[^"]+Z"/g)).toHaveLength(3);
	});

	it("accepts the ISO key from the app", async () => {
		const token = await seedUser("iso-user");
		const res = await ingest(token, batch({ keys: { IntlBackslash: 3 }, keys_total: 3 }));
		expect(res.status).toBe(200);
		const row = await env.DB.prepare(
			"SELECT count FROM key_totals WHERE user_sub = ? AND code = 'IntlBackslash'",
		)
			.bind("iso-user")
			.first();
		expect(row).toEqual({ count: 3 });
	});
});
