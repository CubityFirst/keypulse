# keypulse Worker

One Worker at **https://keypulse.cubityfir.st** that serves both:

- the website: sign in with cubityfir.st (OIDC), per-user dashboard, heatmap, timeline, devices/tokens
- the ingest API the desktop app uploads to: `POST /v1/ingest`

## Ingest API

`POST /v1/ingest` with `Authorization: Bearer kp_…`. Each user creates upload tokens on the site's
Devices page. The token is shown once; only its SHA-256 is stored.

The body is one batch:

```json
{
  "id": "uuid", "device_id": "uuid", "device_name": "PC-NAME", "app_version": "0.1.0",
  "started_at": 1700000000000, "ended_at": 1700021600000,
  "reason": "threshold" | "interval" | "manual",
  "keys_total": 50000,
  "keys": { "KeyA": 1234, "Space": 4000 },
  "mouse": { "left": 0, "right": 0, "middle": 0, "back": 0, "forward": 0, "wheel": 0, "hwheel": 0, "distance_px": 0 },
  "apps": { "code.exe": 31000, "chrome.exe": 12000 }
}
```

`apps` is optional. The desktop app only sends it after the user turns on **Track which apps you type in**, which is off by default.

| Status                              | Meaning                                 | Client should              |
| ----------------------------------- | --------------------------------------- | -------------------------- |
| 200 `{"ok":true,"duplicate":false}` | stored                                  | drop from queue            |
| 200 `{"ok":true,"duplicate":true}`  | batch `id` already stored for this user | drop from queue            |
| 400 `{"error":…}`                   | invalid body                            | don't retry                |
| 401                                 | missing/unknown/revoked token           | keep queued, tell the user |
| 413                                 | body > 256 KB                           | don't retry                |
| 5xx / network                       | transient                               | retry with backoff         |

`KeyboardEvent.code` values that aren't on a full-size ANSI or ISO keyboard are folded into `"Other"`.
Daily totals are bucketed by the UTC day the batch ended.
A blank `device_name` becomes `keypulse device`. An `ended_at` over a day ahead becomes the time received, and a
`started_at` after `ended_at` becomes `ended_at`: refusing those would lose the counts, since apps don't retry a 400.

## Per-app counts

- **Ingest:** app names are reduced to a lowercase file name of at most 64 characters, with no path and no control characters. A blank name becomes `unknown`. Each batch keeps its 100 largest apps; the rest are added together under `(other)`.
- **Storage:** counts go into `app_daily` (user, device, UTC day, app). The normalised JSON is also kept on `batches.apps`.
- **Who sees it:** only the owner, in the overview's "Apps you type in" panel. It follows the device and range filters, and a known program shows a friendly name (`code.exe` is "VS Code"). Per-app counts never appear on public profiles.
- **Deleting:** `POST /account/apps/delete`, from the Account page, clears `app_daily` and `batches.apps` and leaves every other count. Account deletion removes `app_daily` too.

## Clear all data

The Account page's "Danger zone" panel posts to `POST /account/data/delete` with `confirm=delete`. Any other `confirm` value changes nothing and redirects to `/account?data=confirm`.

- **Deletes:** every `batches`, `devices`, `key_totals`, `daily` and `app_daily` row for the user, in one D1 batch.
- **Keeps:** the user row (handle, profile visibility, keyboard layout), sessions and upload tokens. Connected apps keep uploading into a fresh history.
- **Batch ids:** these are cleared too, so a batch the app re-sends after the wipe is stored as new. The app only re-sends batches that never got a 2xx, so in practice it only re-sends batches that were in flight.

## `GET /v1/me`

Uses the same `Authorization: Bearer kp_…` check as ingest, so an unknown or revoked token gets `401`.

It returns `200 {"name","email","picture","token_label"}` with `Cache-Control: no-store`.

- `name`, `email` and `picture` come from the provider's IdentityService when that works, and are written back to `users`. If the lookup fails, the values stored at the last sign-in are returned instead.
- `picture` is always an absolute `https://` URL or `null`. The provider serves avatar URLs publicly, with no cookies needed.

`/app/token` returns `picture` under the same rule.

## `POST /v1/token/revoke`

Signs the app out. It revokes the token in `Authorization: Bearer kp_…`, the same way the Devices page does. There is no request body and no CORS.

- `204`, no body: the token is now revoked.
- `401`: the token was unknown or already revoked, same as ingest. The app treats `2xx` and `401` alike as "signed out".
- Every response has `Cache-Control: no-store`.

## Desktop app sign-in (loopback redirect + PKCE)

The app gets its `kp_` token from a browser sign-in instead of a pasted token, in the style of RFC 8252.

1. The app listens on `http://127.0.0.1:<port>/callback` and creates a `state` and a PKCE `code_verifier`.
2. It opens the browser at
   `GET /app/connect?redirect_uri=http%3A%2F%2F127.0.0.1%3A<port>%2Fcallback&state=…&code_challenge=…&code_challenge_method=S256&device_name=…&device_id=<uuid>`.
   - A signed-out user goes through `/auth/login` first, and the query string is kept.
   - The request is checked before anything is shown:
     - `redirect_uri` must be exactly `http://127.0.0.1:<1024–65535>/callback`.
     - `code_challenge_method` must be `S256`.
     - `code_challenge` must be 43 base64url characters.
     - `state` must be 16–128 URL-safe characters.
     - `device_id` is optional; if present it must be a UUID.
     - `device_name` is trimmed and cut to 64 characters.
   - If anything is invalid, an error page is shown. It **never redirects**.
   - Otherwise the user sees a consent page with **Allow** and **Cancel**.
3. `POST /app/connect` is a same-origin form post with a session.
   - **Allow** stores `sha256(code)` for 60 s and returns `303 <redirect_uri>?code=…&state=…`.
   - **Cancel** returns `303 <redirect_uri>?error=access_denied&state=…`.
4. The app calls `POST /app/token` with the JSON body `{"code", "code_verifier", "redirect_uri"}`. It needs no cookie.
   - The code is consumed atomically, then checked: it must not have expired, `redirect_uri` must match exactly, and `S256(code_verifier)` must equal the challenge.
   - `200 {"token":"kp_…","label":"<device_name>","email":…,"name":…}`: the token is a normal upload token. It shows on the Devices page and can be revoked there.
   - Connecting the same `device_id` again revokes that install's earlier token.
   - `400 {"error":"invalid_grant"}`: the code is unknown, used or expired, the verifier is wrong, or `redirect_uri` doesn't match. The code is burned either way.
   - `400 {"error":"invalid_request"}`: the body is malformed.

The consent page's CSP allows `form-action` to that page's own loopback origin, so the redirect after Allow isn't blocked.
Expired codes are removed by the hourly cron. Codes are also deleted along with a deleted account's other data.

## Public profiles (`/@handle`)

Off by default. On `/account`, a user picks a handle and one of three levels:

- `private`: the page is a 404.
- `counts`: the page shows live all-time totals (as of the last ingest, including today), always rounded (`rounded()`).
- `heatmap`: counts, plus a keyboard heatmap with shading only.

Rules:

- **Handles:** must match `^[a-z0-9_]{3,30}$` and are stored lowercase. They are unique and looked up case-insensitively, and the page has `rel=canonical`. Some names are reserved. A handle can be renamed once per 24 h, and the old handle frees up straight away with no redirect.
- **Going private** always succeeds, even if the handle field holds something invalid.
- **Keyboard layout:** the same form sets how the user's heatmaps are drawn, on the dashboard and the public page. Shape is `ansi`, `iso`, `ansi_split` or `iso_split`; size is `full`, `tkl` (tenkeyless: no numpad, `NumLock` or `Numpad*`), `seventy_five`, `sixty_five` or `sixty` (the compact sizes, matching the desktop app's); key labels are `qwerty`, `dvorak`, `colemak`, `azerty` or `qwertz` (`users.keyboard_shape` / `keyboard_size` / `keyboard_legend`, migrations 0005 and 0007). It's display only: counts stay keyed by physical `KeyboardEvent.code`. A form post without these fields keeps the saved layout.
- **Identical 404s:** private, unknown, invalid and not-in-good-standing handles all get the same 404, with `X-Robots-Tag: noindex, nofollow`. Good standing comes from `IDENTITY.getUser`, cached on the `users` row for 10 minutes. If that lookup fails, the page is a 404.
- **The public heatmap** quantises keys into 8 shading steps, rounded down so rarely used keys stay blank. It hides itself below 10,000 keys. There are no counts, tooltips or tables in the markup.
- **Never public:** name, email, picture, device names, per-app counts, today's figures on their own (they're only in the all-time total), the timeline, and anything else on the dashboard.

## Heatmap display

Both heatmaps have a colour picker: Grayscale, Viridis, Magma, Inferno, Plasma and Cividis. The private dashboard also has a scale picker: square root (the default), linear or log. Choices are kept in `localStorage`. Each key's label switches between light and dark ink, whichever contrasts more with its fill.

## Auth

- OIDC client `oidc_e9ab0f9eccfe8a8a73cd9a9a` (confidential, `client_secret_basic`), Authorization Code + PKCE S256,
  `state` and `nonce` checked, id_token signature verified against JWKS (openid-client with `enableNonRepudiationChecks`).
- Redirect URIs: `https://keypulse.cubityfir.st/auth/callback`, `http://localhost:5173/auth/callback`.
  Post-logout: `https://keypulse.cubityfir.st/`, `http://localhost:5173/`.
- Server-side OIDC calls go through the `OIDC` service binding to `cubityfirst-auth`. On localhost they
  go to the public issuer instead.
- Sessions belong to the site (30 days, stored in D1), keyed on `sub`. Every 5 minutes a session is re-checked through
  the `IDENTITY` RPC binding. It ends if the account is gone, disabled or suspended, must change its password, or was
  signed out everywhere after the session started.
- An hourly cron polls `IdentityService.listDeletedUsers` and deletes all data for deleted accounts.
- No roles or groups gate anything yet. Every signed-in user sees only their own data.

## Secrets

`OIDC_CLIENT_ID` and `OIDC_CLIENT_SECRET` live in `.dev.vars` (gitignored) for local dev. Deploy with
`--secrets-file .dev.vars` to upload them, or use `npx cf workers secrets update`.
The registration URI and access token for changing the OIDC client are in `.dev.vars.oidc-registration`
(gitignored). Send a `PUT` to that URI with the full metadata to change redirect URIs.

## Commands

```sh
npm run dev                                               # http://localhost:5173 (port is fixed)
npm test
npm run check
npx cf d1 migrations apply 7a0b62ea-1baf-4507-ab49-e16bfcbc476a --local   # local schema
npx cf d1 migrations apply 7a0b62ea-1baf-4507-ab49-e16bfcbc476a           # production schema
npx cf deploy --secrets-file .dev.vars
```

## Deploys

Every push to `main` that touches `worker/` is deployed by `.github/workflows/deploy-worker.yml`: tests,
typecheck, build, prod D1 migrations, then `cf deploy`. Pull requests run the same checks with a dry run.
Secrets already on the Worker are kept, so a new secret still goes in with `npx cf workers secrets update`
before the PR that uses it merges. You only need a local `cf deploy` for a hotfix that isn't on `main`.
