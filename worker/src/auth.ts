import { env } from "cloudflare:workers";
import * as client from "openid-client";
import {
	clearCookie,
	cookieName,
	isLocalDev,
	randomToken,
	readCookie,
	redirect,
	safeReturnTo,
	setCookie,
	sha256,
} from "./util.ts";

const SCOPES = "openid profile email roles groups";
const SESSION_TTL_S = 30 * 24 * 60 * 60; // our own session; unrelated to the 1h token lifetime
const FLOW_TTL_S = 10 * 60;
const CALLBACK_PATH = "/auth/callback";

export interface User {
	sub: string;
	email: string | null;
	name: string | null;
	picture: string | null;
	roles: string[];
	groups: string[];
	claims: Record<string, unknown>;
}

export interface Session {
	user: User;
	idToken: string;
	idHash: string;
	isAdmin: boolean;
}

// ---------------------------------------------------------------------------
// Provider configuration (discovery), cached per isolate.
// In production every server-side request to the issuer host goes through the
// OIDC service binding. In local dev the bound Worker isn't running, so fall
// back to the public issuer URL.

const configs = new Map<"binding" | "public", Promise<client.Configuration>>();

function oidcConfig(url: URL): Promise<client.Configuration> {
	const mode = isLocalDev(url) ? "public" : "binding";
	let cached = configs.get(mode);
	if (!cached) {
		const issuer = new URL(env.OIDC_ISSUER);
		const viaBinding: client.CustomFetch = (input, init) =>
			new URL(input).host === issuer.host
				? env.OIDC.fetch(input, init as RequestInit)
				: fetch(input, init as RequestInit);
		cached = client
			.discovery(
				issuer,
				env.OIDC_CLIENT_ID,
				undefined,
				client.ClientSecretBasic(env.OIDC_CLIENT_SECRET),
				{
					...(mode === "binding" ? { [client.customFetch]: viaBinding } : {}),
					// openid-client skips id_token signature checks by default; turn them on (JWKS from discovery).
					execute: [client.enableNonRepudiationChecks],
				},
			)
			.catch((err) => {
				configs.delete(mode);
				throw err;
			});
		configs.set(mode, cached);
	}
	return cached;
}

// ---------------------------------------------------------------------------
// Sign-in

export async function handleLogin(url: URL): Promise<Response> {
	const config = await oidcConfig(url);
	const codeVerifier = client.randomPKCECodeVerifier();
	const state = client.randomState();
	const nonce = client.randomNonce();
	const flowId = randomToken();
	const returnTo = safeReturnTo(url.searchParams.get("return_to"));

	await env.DB.prepare(
		"INSERT INTO auth_flows (id, state, nonce, code_verifier, return_to, created_at) VALUES (?, ?, ?, ?, ?, ?)",
	)
		.bind(await sha256(flowId), state, nonce, codeVerifier, returnTo, Date.now())
		.run();

	const authUrl = client.buildAuthorizationUrl(config, {
		redirect_uri: url.origin + CALLBACK_PATH,
		scope: SCOPES,
		state,
		nonce,
		code_challenge: await client.calculatePKCECodeChallenge(codeVerifier),
		code_challenge_method: "S256",
	});

	return redirect(authUrl.href, {
		"Set-Cookie": setCookie(url, cookieName(url, "kp_flow"), flowId, FLOW_TTL_S),
	});
}

export class SignInError extends Error {
	constructor(
		message: string,
		readonly code: string,
	) {
		super(message);
	}
}

export async function handleCallback(request: Request, url: URL): Promise<Response> {
	const flowCookie = cookieName(url, "kp_flow");
	const flowId = readCookie(request, flowCookie);
	if (!flowId) throw new SignInError("This sign-in link has expired. Please try again.", "no_flow");

	// Single use: fetch and delete in one go. The state must match too, so finishing an older sign-in
	// tab doesn't use up the newer tab's flow, which the cookie now names.
	const flow = await env.DB.prepare(
		"DELETE FROM auth_flows WHERE id = ? AND created_at > ? AND state = ? RETURNING state, nonce, code_verifier, return_to",
	)
		.bind(await sha256(flowId), Date.now() - FLOW_TTL_S * 1000, url.searchParams.get("state") ?? "")
		.first<{ state: string; nonce: string; code_verifier: string; return_to: string }>();
	if (!flow)
		throw new SignInError("This sign-in attempt has expired. Please try again.", "flow_expired");

	const providerError = url.searchParams.get("error");
	if (providerError) {
		throw new SignInError(
			providerError === "access_denied"
				? "cubityfir.st didn't allow this sign-in. Your account may not have access to keypulse."
				: `Sign-in failed (${providerError}).`,
			providerError,
		);
	}

	const config = await oidcConfig(url);
	// Verifies state, PKCE, and the id_token: signature (JWKS), iss, aud == client_id, exp, nonce.
	const tokens = await client.authorizationCodeGrant(config, url, {
		pkceCodeVerifier: flow.code_verifier,
		expectedState: flow.state,
		expectedNonce: flow.nonce,
		idTokenExpected: true,
	});
	const claims = tokens.claims();
	if (!claims || !tokens.id_token)
		throw new SignInError("The provider didn't return an ID token.", "no_id_token");

	const strList = (v: unknown) =>
		Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
	const str = (v: unknown) => (typeof v === "string" && v ? v : null);
	const now = Date.now();
	const user: User = {
		sub: claims.sub,
		email: str(claims.email),
		name: str(claims.name),
		picture: str(claims.picture),
		roles: strList(claims.roles),
		groups: strList(claims.groups),
		claims: { ...claims },
	};

	const sessionId = randomToken();
	await env.DB.batch([
		env.DB.prepare(
			`INSERT INTO users (sub, email, name, picture, roles, groups, claims, created_at, last_login_at)
			 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
			 ON CONFLICT (sub) DO UPDATE SET email = ?2, name = ?3, picture = ?4, roles = ?5, groups = ?6, claims = ?7, last_login_at = ?8`,
		).bind(
			user.sub,
			user.email,
			user.name,
			user.picture,
			JSON.stringify(user.roles),
			JSON.stringify(user.groups),
			JSON.stringify(user.claims),
			now,
		),
		env.DB.prepare(
			"INSERT INTO sessions (id_hash, user_sub, id_token, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
		).bind(await sha256(sessionId), user.sub, tokens.id_token, now, now + SESSION_TTL_S * 1000),
	]);

	const headers = new Headers();
	headers.append("Set-Cookie", clearCookie(url, flowCookie));
	headers.append(
		"Set-Cookie",
		setCookie(url, cookieName(url, "kp_session"), sessionId, SESSION_TTL_S),
	);
	return redirect(safeReturnTo(flow.return_to), headers);
}

// ---------------------------------------------------------------------------
// Sessions

export async function getSession(request: Request, url: URL): Promise<Session | null> {
	const sessionId = readCookie(request, cookieName(url, "kp_session"));
	if (!sessionId) return null;
	const idHash = await sha256(sessionId);
	const now = Date.now();
	const row = await env.DB.prepare(
		`SELECT s.id_token, s.created_at, s.checked_at, u.sub, u.email, u.name, u.picture, u.roles, u.groups, u.claims
		 FROM sessions s JOIN users u ON u.sub = s.user_sub
		 WHERE s.id_hash = ? AND s.expires_at > ?`,
	)
		.bind(idHash, now)
		.first<{
			id_token: string;
			created_at: number;
			checked_at: number;
			sub: string;
			email: string | null;
			name: string | null;
			picture: string | null;
			roles: string;
			groups: string;
			claims: string;
		}>();
	if (!row) return null;

	// Our sessions outlive the provider's, so periodically confirm the account is still in good standing.
	if (!isLocalDev(url) && now - row.checked_at > STANDING_CHECK_MS) {
		const standing = await checkStanding(row.sub, row.created_at);
		if (standing === "revoked") {
			await env.DB.prepare("DELETE FROM sessions WHERE id_hash = ?").bind(idHash).run();
			return null;
		}
		if (standing === "ok") {
			await env.DB.prepare("UPDATE sessions SET checked_at = ? WHERE id_hash = ?")
				.bind(now, idHash)
				.run();
		}
	}
	const roles = JSON.parse(row.roles) as string[];
	return {
		idToken: row.id_token,
		idHash,
		isAdmin: roles.includes("admin"),
		user: {
			sub: row.sub,
			email: row.email,
			name: row.name,
			picture: row.picture,
			roles,
			groups: JSON.parse(row.groups) as string[],
			claims: JSON.parse(row.claims) as Record<string, unknown>,
		},
	};
}

export async function handleLogout(request: Request, url: URL): Promise<Response> {
	const session = await getSession(request, url);
	const headers = { "Set-Cookie": clearCookie(url, cookieName(url, "kp_session")) };
	if (!session) return redirect("/", headers);

	await env.DB.prepare("DELETE FROM sessions WHERE id_hash = ?").bind(session.idHash).run();

	// Already signed out here, so a provider that can't be reached isn't an error.
	const config = await oidcConfig(url).catch((err) => {
		console.error("sign-out discovery failed", err);
		return null;
	});
	if (!config?.serverMetadata().end_session_endpoint) return redirect("/", headers);
	const endSession = client.buildEndSessionUrl(config, {
		id_token_hint: session.idToken,
		post_logout_redirect_uri: url.origin + "/",
	});
	return redirect(endSession.href, headers);
}

export async function purgeExpired(): Promise<void> {
	const now = Date.now();
	await env.DB.batch([
		env.DB.prepare("DELETE FROM sessions WHERE expires_at <= ?").bind(now),
		env.DB.prepare("DELETE FROM auth_flows WHERE created_at <= ?").bind(now - FLOW_TTL_S * 1000),
	]);
}

// ---------------------------------------------------------------------------
// Account standing and deletion, via the provider's IdentityService RPC.

const STANDING_CHECK_MS = 5 * 60 * 1000;

export interface IdentityUser {
	id: string;
	email?: string | null;
	name?: string | null;
	picture?: string | null;
	status: "active" | "disabled" | "suspended";
	sessionsValidAfter: number | null;
	forcePasswordChange: boolean;
}

export interface IdentityService {
	getUser(id: string): Promise<IdentityUser | null>;
	listDeletedUsers(
		sinceMs: number,
		limit?: number,
	): Promise<Array<{ userId: string; deletedAt: number }>>;
}

export const identity = () => env.IDENTITY as unknown as IdentityService;

/** Whether the account exists and is active at the provider. "unknown" if the RPC failed. */
export async function accountStanding(sub: string): Promise<"active" | "inactive" | "unknown"> {
	try {
		const user = await identity().getUser(sub);
		return user && user.status === "active" ? "active" : "inactive";
	} catch (err) {
		console.error("standing lookup failed", err instanceof Error ? err.message : err);
		return "unknown";
	}
}

async function checkStanding(
	sub: string,
	sessionCreatedAt: number,
): Promise<"ok" | "revoked" | "unknown"> {
	try {
		const user = await identity().getUser(sub);
		if (
			!user ||
			user.status !== "active" ||
			user.forcePasswordChange ||
			(user.sessionsValidAfter !== null && user.sessionsValidAfter > sessionCreatedAt)
		) {
			return "revoked";
		}
		return "ok";
	} catch (err) {
		// Don't lock everyone out if the provider is briefly unreachable; retry on the next request.
		console.error("standing check failed", err instanceof Error ? err.message : err);
		return "unknown";
	}
}

// Small pages keep each D1 batch well under the per-invocation query limit.
const PAGE = 20;

/** Deletes all data for accounts deleted at the provider. Runs from the cron. */
export async function syncDeletedUsers(): Promise<number> {
	const db = env.DB;
	const cursorRow = await db
		.prepare("SELECT value FROM meta WHERE key = 'deleted_users_cursor'")
		.first<{ value: string }>();
	let cursor = Number(cursorRow?.value ?? 0);
	let removed = 0;
	for (let page = 0; page < 10; page++) {
		const gone = await identity().listDeletedUsers(cursor, PAGE);
		if (!gone.length) break;
		const stmts = gone.flatMap(({ userId }) =>
			[
				"sessions",
				"app_codes",
				"upload_tokens",
				"batches",
				"devices",
				"key_totals",
				"daily",
				"app_daily",
			]
				.map((t) => db.prepare(`DELETE FROM ${t} WHERE user_sub = ?`).bind(userId))
				.concat(db.prepare("DELETE FROM users WHERE sub = ?").bind(userId)),
		);
		cursor = gone[gone.length - 1].deletedAt;
		stmts.push(
			db
				.prepare(
					"INSERT INTO meta (key, value) VALUES ('deleted_users_cursor', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
				)
				.bind(String(cursor)),
		);
		await db.batch(stmts);
		removed += gone.length;
		if (gone.length < PAGE) break;
	}
	return removed;
}
