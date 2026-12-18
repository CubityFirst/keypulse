import { env } from "cloudflare:workers";
import { TOKEN_PREFIX } from "./ingest.ts";
import { randomToken, sha256 } from "./util.ts";

/**
 * Creates an upload token for a user and returns the plaintext once. Only its hash is stored.
 * With a device id, earlier tokens for the same install are revoked, so reconnecting an app
 * doesn't pile up live tokens.
 */
export async function mintUploadToken(
	userSub: string,
	label: string,
	deviceId: string | null = null,
): Promise<string> {
	const token = TOKEN_PREFIX + randomToken(32);
	const now = Date.now();
	const insert = env.DB.prepare(
		"INSERT INTO upload_tokens (id, user_sub, label, token_hash, hint, created_at, device_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
	).bind(crypto.randomUUID(), userSub, label, await sha256(token), token.slice(-4), now, deviceId);
	if (deviceId) {
		await env.DB.batch([
			env.DB.prepare(
				"UPDATE upload_tokens SET revoked_at = ? WHERE user_sub = ? AND device_id = ? AND revoked_at IS NULL",
			).bind(now, userSub, deviceId),
			insert,
		]);
	} else {
		await insert.run();
	}
	return token;
}
