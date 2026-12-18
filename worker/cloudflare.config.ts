import { bindings, defineConfig, triggers } from "cf/config";
import * as entrypoint from "./src/index.ts" with { type: "cf-worker" };

export default defineConfig({
	worker: {
		name: "keypulse",
		compatibilityDate: "2026-12-08",
		entrypoint,
		domains: ["keypulse.cubityfir.st"],
		triggers: [triggers.scheduled({ schedule: "17 * * * *" })],
		env: {
			// Batches, users, sessions, upload tokens. Schema: ./migrations.
			DB: bindings.d1({ id: "7a0b62ea-1baf-4507-ab49-e16bfcbc476a", name: "keypulse" }),
			// The cubityfir.st identity provider. Server-side OIDC requests (discovery,
			// JWKS, token, end-session) go through this binding, never the public URL.
			OIDC: bindings.worker({ worker: "cubityfirst-auth" }),
			// Account lookups (standing checks, deleted-account cleanup) over RPC.
			IDENTITY: bindings.worker({ worker: "cubityfirst-auth", exportName: "IdentityService" }),
			OIDC_ISSUER: bindings.text("https://auth.cubityfir.st"),
			OIDC_CLIENT_ID: bindings.secret(),
			OIDC_CLIENT_SECRET: bindings.secret(),
		},
	},
});
