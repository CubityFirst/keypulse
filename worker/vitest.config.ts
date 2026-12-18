import path from "node:path";
import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vite-plus";

// A stand-in for the `cubityfirst-auth` Worker: serves discovery so the sign-in redirect can be tested.
// Its IdentityService knows "user-1" and "user-3" (signed out everywhere at t=5000); "user-2" was deleted.
const fakeIdp = `import { WorkerEntrypoint } from "cloudflare:workers";
export class IdentityService extends WorkerEntrypoint {
	getUser(id) {
		if (id === "user-1") return { id, status: "active", sessionsValidAfter: null, forcePasswordChange: false };
		if (id === "user-3") return { id, status: "active", sessionsValidAfter: 5000, forcePasswordChange: false };
		if (id === "me-fresh") return { id, status: "active", sessionsValidAfter: null, forcePasswordChange: false, name: "Fresh Name", email: "fresh@example.com", picture: "https://auth.cubityfir.st/avatars/me-fresh?v=2" };
		if (id === "me-http") return { id, status: "active", sessionsValidAfter: null, forcePasswordChange: false, picture: "http://insecure.example/p.png" };
		if (id.startsWith("pub-")) return { id, status: "active", sessionsValidAfter: null, forcePasswordChange: false };
		if (id.startsWith("susp-")) return { id, status: "suspended", sessionsValidAfter: null, forcePasswordChange: false };
		if (id.startsWith("dis-")) return { id, status: "disabled", sessionsValidAfter: null, forcePasswordChange: false };
		return null;
	}
	listDeletedUsers(since) {
		return since < 1000 ? [{ userId: "user-2", deletedAt: 1000, deletedBy: "self" }] : [];
	}
}
export default { fetch(req) {
	const u = new URL(req.url);
	if (u.pathname === "/.well-known/openid-configuration") return Response.json({
		issuer: "https://auth.cubityfir.st",
		authorization_endpoint: "https://auth.cubityfir.st/oauth/authorize",
		token_endpoint: "https://auth.cubityfir.st/oauth/token",
		jwks_uri: "https://auth.cubityfir.st/oauth/jwks",
		end_session_endpoint: "https://auth.cubityfir.st/oauth/logout",
		response_types_supported: ["code"],
		id_token_signing_alg_values_supported: ["RS256"],
		code_challenge_methods_supported: ["S256"],
	});
	return new Response("not found", { status: 404 });
} }`;

export default defineConfig({
	plugins: [
		cloudflareTest(async () => ({
			config: true,
			miniflare: {
				bindings: {
					TEST_MIGRATIONS: await readD1Migrations(path.join(import.meta.dirname, "migrations")),
					OIDC_CLIENT_ID: "test-client",
					OIDC_CLIENT_SECRET: "sk_test",
				},
				workers: [
					{
						name: "cubityfirst-auth",
						modules: true,
						script: fakeIdp,
						compatibilityDate: "2026-12-08",
					},
				],
			},
		})),
	],
});
