// GET /v1/me: "whose upload token is this?" for the desktop app's account badge.

import { env } from "cloudflare:workers";
import { identity } from "./auth.ts";
import { authenticate } from "./ingest.ts";
import { httpsOrNull, json } from "./util.ts";

export async function handleMe(request: Request): Promise<Response> {
	const auth = await authenticate(request);
	if (!auth) {
		return new Response(JSON.stringify({ error: "invalid or revoked upload token" }), {
			status: 401,
			headers: {
				"Content-Type": "application/json",
				"Cache-Control": "no-store",
				"WWW-Authenticate": 'Bearer realm="keypulse"',
			},
		});
	}
	const row = await env.DB.prepare(
		`SELECT u.name, u.email, u.picture, t.label FROM upload_tokens t JOIN users u ON u.sub = t.user_sub
		 WHERE t.id = ?`,
	)
		.bind(auth.tokenId)
		.first<{ name: string | null; email: string | null; picture: string | null; label: string }>();
	if (!row) return json({ error: "invalid or revoked upload token" }, 401);

	// Prefer the provider's current profile (e.g. a new picture) and remember it; fall back to what
	// we stored at the last sign-in if the lookup fails.
	let { name, email, picture } = row;
	try {
		const fresh = await identity().getUser(auth.userSub);
		if (fresh) {
			name = fresh.name ?? name;
			email = fresh.email ?? email;
			picture = fresh.picture === undefined ? picture : fresh.picture;
			if (name !== row.name || email !== row.email || picture !== row.picture) {
				await env.DB.prepare("UPDATE users SET name = ?, email = ?, picture = ? WHERE sub = ?")
					.bind(name, email, picture, auth.userSub)
					.run();
			}
		}
	} catch (err) {
		console.error("me: identity lookup failed", err instanceof Error ? err.message : err);
	}

	return json({ name, email, picture: httpsOrNull(picture), token_label: row.label });
}
