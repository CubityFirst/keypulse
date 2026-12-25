import { env } from "cloudflare:workers";
import {
	SignInError,
	getSession,
	handleCallback,
	handleLogin,
	handleLogout,
	purgeExpired,
	syncDeletedUsers,
	type Session,
} from "./auth.ts";
import {
	handleConnectGet,
	handleConnectPost,
	handleToken,
	purgeExpiredCodes,
} from "./appconnect.ts";
import { handleDownload } from "./download.ts";
import { handleIngest } from "./ingest.ts";
import { handleMe, handleRevokeSelf } from "./me.ts";
import {
	PROFILE_MESSAGES,
	PUBLIC_PATH,
	handleProfilePost,
	handlePublicProfile,
	loadKeyboardLayout,
	loadProfileSettings,
} from "./profile.ts";
import { ASSET_VERSION, CSS, FAVICON_SVG, JS } from "./static.ts";
import {
	deleteAllData,
	deleteAppData,
	hasAnyData,
	hasAppData,
	listDevices,
	listTokens,
	loadDashboard,
} from "./stats.ts";
import { mintUploadToken } from "./tokens.ts";
import { isSameOrigin, json, redirect } from "./util.ts";
import * as views from "./views.ts";

const STATIC: Record<string, [string, string]> = {
	"/static/app.css": [CSS, "text/css; charset=utf-8"],
	"/static/app.js": [JS, "text/javascript; charset=utf-8"],
	"/static/icon.svg": [FAVICON_SVG, "image/svg+xml"],
	// Browsers still probe this when a response names no icon; modern ones accept SVG here.
	"/favicon.ico": [FAVICON_SVG, "image/svg+xml"],
};

// Pages that need a session. Signed out, these go to sign-in and any other GET is a 404,
// so a new signed-in page must be added here too.
const SIGNED_IN_PAGES = new Set(["/devices", "/account", "/app/connect"]);

async function route(request: Request, url: URL): Promise<Response> {
	const { pathname } = url;
	const method = request.method;

	// --- Machine endpoints -------------------------------------------------
	if (pathname === "/v1/ingest") {
		if (method !== "POST") return json({ error: "method not allowed" }, 405);
		return handleIngest(request);
	}
	if (pathname === "/v1/me") {
		if (method !== "GET") return json({ error: "method not allowed" }, 405);
		return handleMe(request);
	}
	if (pathname === "/v1/token/revoke") {
		if (method !== "POST") return json({ error: "method not allowed" }, 405);
		return handleRevokeSelf(request);
	}
	if (pathname === "/app/token") {
		if (method !== "POST") return json({ error: "method not allowed" }, 405);
		return handleToken(request);
	}
	if (pathname === "/healthz") return json({ ok: true });

	const asset = STATIC[pathname];
	if (asset) {
		return new Response(asset[0], {
			headers: {
				"Content-Type": asset[1],
				// Long-cache only the exact version this build links to; anything else (e.g. mid-rollout) stays short.
				"Cache-Control":
					url.searchParams.get("v") === ASSET_VERSION
						? "public, max-age=31536000, immutable"
						: "public, max-age=60",
				"X-Content-Type-Options": "nosniff",
			},
		});
	}

	// --- Auth ------------------------------------------------------------
	if (pathname === "/auth/login" && method === "GET") return handleLogin(url);
	if (pathname === "/auth/callback" && method === "GET") {
		try {
			return await handleCallback(request, url);
		} catch (err) {
			const message =
				err instanceof SignInError
					? err.message
					: "Something went wrong verifying your sign-in. Please try again.";
			console.error("sign-in failed", err instanceof Error ? `${err.name}: ${err.message}` : err);
			return views.page(views.signInError(message), { title: "Sign-in failed", status: 400 });
		}
	}
	if (pathname === "/auth/logout" && method === "POST") {
		if (!isSameOrigin(request, url)) return new Response("Forbidden", { status: 403 });
		return handleLogout(request, url);
	}

	// --- The latest release's installer, for anyone.
	if (pathname === "/download" && (method === "GET" || method === "HEAD")) return handleDownload();

	// --- Public profiles: identical for every viewer, so resolved before any session lookup.
	const publicMatch = PUBLIC_PATH.exec(pathname);
	if (publicMatch && (method === "GET" || method === "HEAD")) {
		return handlePublicProfile(publicMatch[1], url);
	}

	// --- Pages -----------------------------------------------------------
	const session = await getSession(request, url);
	if (method === "POST" && !isSameOrigin(request, url))
		return new Response("Forbidden", { status: 403 });

	if (pathname === "/" && method === "GET") {
		if (!session) return views.page(views.landing());
		const days = [30, 90, 365].includes(Number(url.searchParams.get("days")))
			? Number(url.searchParams.get("days"))
			: 30;
		const device = url.searchParams.get("device");
		const [data, layout] = await Promise.all([
			loadDashboard(session.user.sub, device || null, days),
			loadKeyboardLayout(session.user.sub),
		]);
		if (device && !data.devices.some((d) => d.device_id === device)) return redirect("/");
		return views.page(views.dashboard(data, days, session, layout), { session, nav: "/" });
	}

	if (!session) {
		if (method === "GET") {
			if (!SIGNED_IN_PAGES.has(pathname))
				return views.page(views.notFound(), { title: "Not found", status: 404 });
			return redirect(`/auth/login?return_to=${encodeURIComponent(pathname + url.search)}`);
		}
		return new Response("Unauthorized", { status: 401 });
	}

	if (pathname === "/devices" && method === "GET") return devicesPage(session, url);
	if (pathname === "/devices/tokens" && method === "POST") {
		const form = await request.formData();
		const rawLabel = form.get("label");
		const label =
			(typeof rawLabel === "string" ? rawLabel.trim().slice(0, 60) : "") || "Unnamed device";
		const token = await mintUploadToken(session.user.sub, label);
		// Rendered directly (not redirected) so the plaintext token is shown exactly once.
		return devicesPage(session, url, { token, label });
	}
	const revoke = /^\/devices\/tokens\/([0-9a-f-]{36})\/revoke$/.exec(pathname);
	if (revoke && method === "POST") {
		await env.DB.prepare(
			"UPDATE upload_tokens SET revoked_at = ? WHERE id = ? AND user_sub = ? AND revoked_at IS NULL",
		)
			.bind(Date.now(), revoke[1], session.user.sub)
			.run();
		return redirect("/devices");
	}

	if (pathname === "/app/connect" && method === "GET") return handleConnectGet(url, session);
	if (pathname === "/app/connect" && method === "POST") return handleConnectPost(request, session);

	if (pathname === "/account" && method === "GET") {
		const [profile, hasApps, hasData] = await Promise.all([
			loadProfileSettings(session.user.sub),
			hasAppData(session.user.sub),
			hasAnyData(session.user.sub),
		]);
		const key = url.searchParams.get("profile");
		let flash: { message: string; ok: boolean } | null = null;
		if (key && key in PROFILE_MESSAGES) {
			const detail = url.searchParams.get("detail");
			const extra =
				key === "private_kept" && detail && detail in PROFILE_MESSAGES
					? PROFILE_MESSAGES[detail]
					: "";
			flash = { message: PROFILE_MESSAGES[key] + extra, ok: key === "saved" };
		}
		const apps = { hasData: hasApps, deleted: url.searchParams.get("apps") === "deleted" };
		const dataParam = url.searchParams.get("data");
		const danger = {
			hasData,
			cleared: dataParam === "cleared",
			mismatch: dataParam === "confirm",
		};
		return views.page(views.accountPage(session, profile, url.origin, flash, apps, danger), {
			title: "Account",
			session,
			nav: "/account",
		});
	}
	if (pathname === "/account/profile" && method === "POST") {
		return handleProfilePost(request, session.user.sub);
	}
	if (pathname === "/account/apps/delete" && method === "POST") {
		await deleteAppData(session.user.sub);
		return redirect("/account?apps=deleted#apps");
	}
	if (pathname === "/account/data/delete" && method === "POST") {
		// Typed confirmation, checked here too, so a stray or scripted POST can't wipe everything.
		const typed = (await request.formData()).get("confirm");
		if (typeof typed !== "string" || typed.trim().toLowerCase() !== views.CLEAR_PHRASE)
			return redirect("/account?data=confirm#danger");
		await deleteAllData(session.user.sub);
		return redirect("/account?data=cleared#danger");
	}

	return views.page(views.notFound(), { title: "Not found", session, status: 404 });
}

async function devicesPage(session: Session, url: URL, created?: { token: string; label: string }) {
	const [devices, tokens] = await Promise.all([
		listDevices(session.user.sub),
		listTokens(session.user.sub),
	]);
	return views.page(views.devicesPage(devices, tokens, url.origin, created), {
		title: "Devices",
		session,
		nav: "/devices",
	});
}

export default {
	async fetch(request): Promise<Response> {
		const url = new URL(request.url);
		try {
			return await route(request, url);
		} catch (err) {
			console.error("unhandled", err instanceof Error ? (err.stack ?? err.message) : err);
			if (url.pathname.startsWith("/v1/")) return json({ error: "internal error" }, 500);
			return new Response("Internal error", { status: 500 });
		}
	},
	async scheduled(): Promise<void> {
		await purgeExpired();
		await purgeExpiredCodes();
		const removed = await syncDeletedUsers();
		if (removed) console.log(`removed data for ${removed} deleted account(s)`);
	},
} satisfies ExportedHandler<Env>;
