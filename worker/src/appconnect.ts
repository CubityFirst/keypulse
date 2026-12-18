// Desktop app sign-in: loopback redirect + PKCE (RFC 8252 style).
//
//   app → GET  /app/connect?redirect_uri=http://127.0.0.1:<port>/callback&state&code_challenge&…  (browser, consent)
//       → POST /app/connect (Allow) → 303 <redirect_uri>?code&state
//   app → POST /app/token {code, code_verifier, redirect_uri} → {token: "kp_…", …}

import { env } from "cloudflare:workers";
import type { Session } from "./auth.ts";
import { mintUploadToken } from "./tokens.ts";
import { base64url, httpsOrNull, json, randomToken, redirect, sha256 } from "./util.ts";
import * as views from "./views.ts";

const CODE_TTL_MS = 60_000;
const LOOPBACK = /^http:\/\/127\.0\.0\.1:(\d{1,5})\/callback$/;
const CHALLENGE = /^[A-Za-z0-9_-]{43}$/;
const STATE = /^[A-Za-z0-9._~-]{16,128}$/;
const VERIFIER = /^[A-Za-z0-9._~-]{43,128}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export interface ConnectParams {
	redirect_uri: string;
	state: string;
	code_challenge: string;
	device_name: string;
	device_id: string | null;
}

function validRedirect(uri: string): boolean {
	const m = LOOPBACK.exec(uri);
	if (!m) return false;
	const port = Number(m[1]);
	return port >= 1024 && port <= 65535;
}

/** Validates the connect request. Returns an error message, or the cleaned params. */
export function parseConnect(get: (k: string) => string | null): ConnectParams | string {
	const redirect_uri = get("redirect_uri") ?? "";
	if (!validRedirect(redirect_uri)) return "The app sent an invalid return address.";
	if (get("code_challenge_method") !== "S256") return "The app must use PKCE with S256.";
	const code_challenge = get("code_challenge") ?? "";
	if (!CHALLENGE.test(code_challenge)) return "The app sent an invalid code challenge.";
	const state = get("state") ?? "";
	if (!STATE.test(state)) return "The app sent an invalid state value.";
	const rawId = get("device_id");
	if (rawId && !UUID.test(rawId)) return "The app sent an invalid device id.";
	const device_name = (get("device_name") ?? "").trim().slice(0, 64) || "keypulse device";
	return {
		redirect_uri,
		state,
		code_challenge,
		device_name,
		device_id: rawId ? rawId.toLowerCase() : null,
	};
}

export function handleConnectGet(url: URL, session: Session): Response {
	const params = parseConnect((k) => url.searchParams.get(k));
	if (typeof params === "string") {
		return views.page(views.connectError(params), { title: "Can't connect", session, status: 400 });
	}
	return views.page(views.connectConsent(params, session), {
		title: "Connect app",
		session,
		// The Allow/Cancel post ends in a redirect to the app's loopback listener.
		formActionExtra: [new URL(params.redirect_uri).origin],
	});
}

export async function handleConnectPost(request: Request, session: Session): Promise<Response> {
	const form = await request.formData();
	const params = parseConnect((k) => {
		const v = form.get(k);
		return typeof v === "string" ? v : null;
	});
	if (typeof params === "string") {
		return views.page(views.connectError(params), { title: "Can't connect", session, status: 400 });
	}
	const back = new URL(params.redirect_uri);
	back.searchParams.set("state", params.state);

	if (form.get("decision") !== "allow") {
		back.searchParams.set("error", "access_denied");
		return redirect(back.href);
	}

	const code = randomToken(32);
	const now = Date.now();
	await env.DB.prepare(
		`INSERT INTO app_codes (code_hash, user_sub, code_challenge, redirect_uri, device_name, device_id, created_at, expires_at)
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
	)
		.bind(
			await sha256(code),
			session.user.sub,
			params.code_challenge,
			params.redirect_uri,
			params.device_name,
			params.device_id,
			now,
			now + CODE_TTL_MS,
		)
		.run();
	back.searchParams.set("code", code);
	return redirect(back.href);
}

export async function handleToken(request: Request): Promise<Response> {
	let body: unknown;
	try {
		const text = await request.text();
		if (text.length > 4096) return json({ error: "invalid_request" }, 400);
		body = JSON.parse(text);
	} catch {
		return json({ error: "invalid_request" }, 400);
	}
	const b = (body ?? {}) as Record<string, unknown>;
	const { code, code_verifier, redirect_uri } = b;
	if (
		typeof code !== "string" ||
		!code ||
		code.length > 256 ||
		typeof code_verifier !== "string" ||
		!VERIFIER.test(code_verifier) ||
		typeof redirect_uri !== "string" ||
		!redirect_uri
	) {
		return json({ error: "invalid_request" }, 400);
	}

	// Consume first so a code works exactly once, whatever happens next.
	const row = await env.DB.prepare(
		`DELETE FROM app_codes WHERE code_hash = ?
		 RETURNING user_sub, code_challenge, redirect_uri, device_name, device_id, expires_at`,
	)
		.bind(await sha256(code))
		.first<{
			user_sub: string;
			code_challenge: string;
			redirect_uri: string;
			device_name: string;
			device_id: string | null;
			expires_at: number;
		}>();
	if (!row || row.expires_at <= Date.now() || row.redirect_uri !== redirect_uri) {
		return json({ error: "invalid_grant" }, 400);
	}
	const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(code_verifier));
	if (base64url(new Uint8Array(digest)) !== row.code_challenge) {
		return json({ error: "invalid_grant" }, 400);
	}

	const user = await env.DB.prepare("SELECT email, name, picture FROM users WHERE sub = ?")
		.bind(row.user_sub)
		.first<{ email: string | null; name: string | null; picture: string | null }>();
	if (!user) return json({ error: "invalid_grant" }, 400);

	const token = await mintUploadToken(row.user_sub, row.device_name, row.device_id);
	return json({
		token,
		label: row.device_name,
		email: user.email,
		name: user.name,
		picture: httpsOrNull(user.picture),
	});
}

export async function purgeExpiredCodes(): Promise<void> {
	await env.DB.prepare("DELETE FROM app_codes WHERE expires_at <= ?").bind(Date.now()).run();
}
