import { ASSET_VERSION, ICON_INLINE } from "./static.ts";
import type { Session } from "./auth.ts";
import {
	DEFAULT_LAYOUT,
	LEGENDS,
	SHAPES,
	SIZES,
	type KeyCap,
	type KeyboardLayout,
	type Legend,
	type Shape,
	type Size,
	board,
} from "./keyboard.ts";
import {
	AVG_PPI,
	type Raw,
	ago,
	compact,
	distance,
	full,
	html,
	isoDate,
	raw,
	rounded,
} from "./html.ts";
import type { ConnectParams } from "./appconnect.ts";
import type { ProfileSettings } from "./profile.ts";
import type { AppRow, Dashboard, DayRow, Device, PublicProfile, UploadToken } from "./stats.ts";

function csp(formActionExtra: string[] = []): string {
	return [
		"default-src 'none'",
		"style-src 'self'",
		"script-src 'self'",
		"img-src 'self' https: data:",
		"connect-src 'self'",
		["form-action 'self' https://auth.cubityfir.st", ...formActionExtra].join(" "),
		"frame-ancestors 'none'",
		"base-uri 'none'",
	].join("; ");
}

export function page(
	body: Raw,
	opts: {
		title?: string;
		session?: Session | null;
		nav?: string;
		status?: number;
		/** Extra origins forms on this page may submit or redirect to. */
		formActionExtra?: string[];
		/** Absolute canonical URL for this page. */
		canonical?: string;
	} = {},
): Response {
	const { session, nav } = opts;
	const doc = html`<!doctype html>
		<html lang="en">
			<head>
				<meta charset="utf-8" />
				<meta name="viewport" content="width=device-width, initial-scale=1" />
				<title>${opts.title ? `${opts.title} · keypulse` : "keypulse"}</title>
				${opts.canonical ? html`<link rel="canonical" href="${opts.canonical}" />` : ""}
				<link rel="icon" href="/static/icon.svg?v=${ASSET_VERSION}" type="image/svg+xml" />
				<link rel="stylesheet" href="/static/app.css?v=${ASSET_VERSION}" />
				<script src="/static/app.js?v=${ASSET_VERSION}" defer></script>
			</head>
			<body>
				<header class="top">
					<a class="brand" href="/">${raw(ICON_INLINE("brand-mark"))}keypulse</a>
					${
						session
							? html`<nav class="nav">
										${navLink("/", "Overview", nav)} ${navLink("/devices", "Devices", nav)}
										${navLink("/account", "Account", nav)}
									</nav>
									<a class="btn sm" href="/download">Download</a>
									<div class="who">
										${avatar(session)}
										<span>${session.user.name ?? session.user.email ?? "Signed in"}</span>
										<form class="inline" method="post" action="/auth/logout">
											<button class="btn quiet sm" type="submit">Sign out</button>
										</form>
									</div>`
							: html`<nav class="nav"></nav>
									<a class="btn sm" href="/download">Download</a>`
					}
				</header>
				<main>${body}</main>
				<footer><span>Counts only. Never what you type.</span><span>keypulse</span></footer>
			</body>
		</html>`;
	return new Response(doc.value, {
		status: opts.status ?? 200,
		headers: {
			"Content-Type": "text/html; charset=utf-8",
			"Cache-Control": "no-store",
			"Content-Security-Policy": csp(opts.formActionExtra),
			"X-Content-Type-Options": "nosniff",
			"Referrer-Policy": "same-origin",
		},
	});
}

function navLink(href: string, label: string, current?: string) {
	return html`<a href="${href}" ${current === href ? raw('aria-current="page"') : ""}>${label}</a>`;
}

function initials(session: Session): string {
	const src = session.user.name ?? session.user.email ?? "?";
	const parts = src
		.replace(/@.*/, "")
		.split(/[\s._-]+/)
		.filter(Boolean);
	const first = (part = "") => [...part][0]; // a whole character, even an emoji
	return ((first(parts[0]) ?? "?") + (first(parts[1]) ?? "")).toUpperCase();
}

function avatar(session: Session, size = "") {
	const pic = session.user.picture;
	return html`<span class="avatar ${size}" aria-hidden="true"
		>${initials(session)}${
			pic && pic.startsWith("https://")
				? html`<img data-avatar src="${pic}" alt="" referrerpolicy="no-referrer" />`
				: ""
		}</span
	>`;
}

// ---------------------------------------------------------------------------

export function landing(): Raw {
	return html`<section class="hero">
		<div>
			${keyboardSvg(new Map(), { decorative: true, live: true })}
			<h1>keypulse</h1>
			<p>
				Your keystrokes and clicks, counted on your own machines and charted here. Counts only,
				never what you type.
			</p>
			<div class="row center">
				<a class="btn primary" href="/download">Download for Windows</a>
				<a class="btn" href="/auth/login">Sign in with cubityfir.st</a>
			</div>
		</div>
	</section>`;
}

export function signInError(message: string): Raw {
	return html`<section class="hero">
		<div>
			<h1 class="h-sm">Couldn't sign you in</h1>
			<p>${message}</p>
			<a class="btn primary" href="/auth/login">Try again</a>
		</div>
	</section>`;
}

const RANGES = [
	[30, "30 days"],
	[90, "90 days"],
	[365, "1 year"],
] as const;

export function dashboard(
	d: Dashboard,
	days: number,
	session: Session,
	layout: KeyboardLayout = DEFAULT_LAYOUT,
): Raw {
	const qs = (o: { device?: string | null; days?: number }) => {
		const p = new URLSearchParams();
		const dev = o.device === undefined ? d.deviceFilter : o.device;
		const n = o.days ?? days;
		if (dev) p.set("device", dev);
		if (n !== 30) p.set("days", String(n));
		const s = p.toString();
		return s ? `/?${s}` : "/";
	};
	const firstName = (session.user.name ?? "").split(" ")[0];
	const hasData = d.allTime.keys > 0 || d.allTime.clicks > 0 || d.devices.length > 0;

	if (!hasData) {
		return html`<h1>${firstName ? `Hi, ${firstName}` : "Overview"}</h1>
			<p class="sub">Nothing uploaded yet.</p>
			${
				d.hasToken
					? html`<div class="panel empty">
							<p>
								You have an upload token. Once the keypulse app sends its first batch, your stats
								will show up here.
							</p>
							<a class="btn" href="/devices">Manage upload tokens</a>
						</div>`
					: html`<div class="panel empty">
							<p>
								Create an upload token, paste it into the keypulse app's settings, and your first
								batch will show up here.
							</p>
							<div class="row center">
								<a class="btn primary" href="/devices">Create an upload token</a>
								<a class="btn" href="/download">Download the app</a>
							</div>
						</div>`
			}`;
	}

	const devName = d.devices.find((x) => x.device_id === d.deviceFilter)?.name;
	return html`<h1>${firstName ? `Hi, ${firstName}` : "Overview"}</h1>
		<p class="sub">
			${devName ? html`Showing <b>${devName}</b> only.` : "All your devices."} Days are UTC.
		</p>

		<div class="filters" role="group" aria-label="Filters">
			<div class="seg" aria-label="Device">
				<a href="${qs({ device: null })}" aria-current="${String(!d.deviceFilter)}">All devices</a>
				${d.devices.map(
					(dev) =>
						html`<a
							href="${qs({ device: dev.device_id })}"
							aria-current="${String(d.deviceFilter === dev.device_id)}"
							>${dev.name}</a
						>`,
				)}
			</div>
			<div class="seg" aria-label="Range">
				${RANGES.map(([n, label]) => html`<a href="${qs({ days: n })}" aria-current="${String(days === n)}">${label}</a>`)}
			</div>
		</div>

		<div class="tiles">
			${tile("Keys, all time", d.allTime.keys, `${full(d.today.keys)} today`)}
			${tile("Clicks, all time", d.allTime.clicks, `${full(d.today.clicks)} today`)}
			${tile("Scroll notches, all time", d.allTime.scroll, `${full(d.today.scroll)} today`)}
			${tile(
				"Mouse travel, all time",
				d.allTime.distance_px,
				`${distance(d.today.distance_px)} today · at ${AVG_PPI} PPI`,
				distance(d.allTime.distance_px),
			)}
		</div>

		<section class="panel" aria-labelledby="h-heat">
			<div class="panel-head">
				<h2 id="h-heat">Keyboard heatmap · all time</h2>
				${heatControls(false)}
			</div>
			${keyboardSvg(d.keys, { layout })} ${keyTable(d.keys, layout)}
		</section>

		<section class="panel" aria-labelledby="h-time">
			<div class="panel-head">
				<h2 id="h-time">Keys per day · last ${days} days</h2>
				<span class="muted num">${full(d.days.reduce((s, r) => s + r.keys, 0))} keys in range</span>
			</div>
			${timeline(d.days)} ${dayTable(d.days)}
		</section>

		${appsPanel(d, days)}

		<section class="panel" aria-labelledby="h-dev">
			<div class="panel-head">
				<h2 id="h-dev">Devices</h2>
				<a class="muted" href="/devices">Manage</a>
			</div>
			${devicesTable(d.devices)}
		</section>`;
}

function tile(label: string, value: number, delta: string, shown = compact(value)) {
	return html`<div class="tile" title="${full(value)}">
		<div class="label">${label}</div>
		<div class="value num">${shown}</div>
		<div class="delta">${delta}</div>
	</div>`;
}

// ---------------------------------------------------------------------------
// Keyboard heatmap: one sequential ramp (surface → ink), sqrt-scaled.

const U = 40; // px per key unit in the viewBox
const PUBLIC_STEPS = 8;
const HOT_AT = 0.45;
const band = (level: number) =>
	level === 0
		? "little or no usage"
		: level <= 2
			? "low usage"
			: level <= 5
				? "medium usage"
				: "high usage";
const GAP = 4;

/** One key outline, inset by `inset` px: a rounded rect, or an L for ISO Enter. */
function capShape(cls: string, cap: KeyCap, inset: number, extra: Raw | string = ""): Raw {
	const x0 = cap.x * U + GAP / 2 + inset;
	const y0 = cap.y * U + GAP / 2 + inset;
	const x1 = (cap.x + cap.w) * U - GAP / 2 - inset;
	const y1 = (cap.y + cap.h) * U - GAP / 2 - inset;
	const r = 6 - inset;
	if (!cap.notch) {
		return html`<rect
			class="${cls}"
			x="${x0}"
			y="${y0}"
			width="${x1 - x0}"
			height="${y1 - y0}"
			rx="${r}"
			${extra}
		/>`;
	}
	// Lower-left corner cut away: the top row is full width, the row below starts `notch` units in.
	const xn = (cap.x + cap.notch) * U + GAP / 2 + inset;
	const ym = (cap.y + 1) * U - GAP / 2 - inset;
	const pts: Array<[number, number]> = [
		[x0, y0],
		[x1, y0],
		[x1, y1],
		[xn, y1],
		[xn, ym],
		[x0, ym],
	];
	let d = "";
	pts.forEach(([cx, cy], i) => {
		const [px, py] = pts[(i + pts.length - 1) % pts.length];
		const [nx, ny] = pts[(i + 1) % pts.length];
		const toward = (tx: number, ty: number) => {
			const len = Math.hypot(tx - cx, ty - cy);
			const k = Math.min(r, len / 2) / len;
			return `${+(cx + (tx - cx) * k).toFixed(2)} ${+(cy + (ty - cy) * k).toFixed(2)}`;
		};
		d += `${i ? "L" : "M"}${toward(px, py)} Q${cx} ${cy} ${toward(nx, ny)} `;
	});
	return html`<path class="${cls}" d="${d.trim()}Z" ${extra} />`;
}

export function keyboardSvg(
	counts: Map<string, number>,
	// live: keys light up as they are pressed in this page (nothing is recorded or sent).
	// public: shading only, quantised to a few steps, with no counts anywhere in the markup.
	opts: { decorative?: boolean; live?: boolean; public?: boolean; layout?: KeyboardLayout } = {},
): Raw {
	const kb = board(opts.layout);
	let max = 0;
	for (const cap of kb.caps) max = Math.max(max, counts.get(cap.code) ?? 0);
	const total = [...counts.values()].reduce((a, b) => a + b, 0);
	const drawn = new Set(kb.caps.map((c) => c.code));
	const ranked = [...counts.entries()].filter(([c]) => drawn.has(c)).sort((a, b) => b[1] - a[1]);
	const labelled = new Set<string>(); // split boards draw Space twice; only the first is announced
	const top = new Set(ranked.slice(0, 3).map(([c]) => c));

	const keys = kb.caps.map((cap) => {
		const n = counts.get(cap.code) ?? 0;
		const t = max > 0 ? Math.sqrt(n / max) : 0;
		// Label centre: ISO Enter's label is centred over its narrower lower part, on the row line.
		const lx = (cap.x + (cap.notch ?? 0) + (cap.w - (cap.notch ?? 0)) / 2) * U;
		const ly = (cap.y + cap.h / 2) * U;
		// Public heatmaps snap to PUBLIC_STEPS bands so before/after comparisons can't recover counts.
		// Rounding down also hides rarely used keys, so a single press never flips a key on.
		const level = opts.public ? Math.min(PUBLIC_STEPS, Math.floor(t * PUBLIC_STEPS)) : 0;
		const shade = opts.public ? level / PUBLIC_STEPS : t;
		const heat = (opts.public ? level > 0 : n > 0) ? 0.06 + 0.86 * shade : 0;
		// Label colour flips where light-on-fill and dark-on-fill contrast are equal (~0.45 overlay).
		const cls = [
			"cap",
			heat > 0 ? "warm" : "",
			heat > HOT_AT ? "hot" : "",
			!opts.public && top.has(cap.code) ? "top" : "",
		].join(" ");
		const name = cap.label || cap.code;
		const pct = total > 0 ? ((n / total) * 100).toFixed(n / total < 0.001 ? 3 : 1) : "0";
		const tip = `${name}|${full(n)}|${pct}% of keys · ${cap.code}`;
		let a11y: Raw | string = "";
		if (labelled.has(cap.code)) {
			// A repeat (the right half of a split Space): hidden from screen readers, same tooltip.
			a11y =
				opts.public || opts.decorative
					? raw('aria-hidden="true"')
					: html`aria-hidden="true" data-tip="${tip}"`;
		} else if (opts.public) {
			a11y = html`role="img" aria-label="${name}: ${band(level)}"`;
		} else if (!opts.decorative) {
			a11y = html`tabindex="0" role="img" aria-label="${name}: ${full(n)}" data-tip="${tip}"`;
		}
		labelled.add(cap.code);
		const p = opts.public ? 2 : 3;
		return html`<g class="${cls}" data-code="${cap.code}" ${a11y}>
			${capShape("base", cap, 0)} ${opts.live ? capShape("glow", cap, 0.5) : ""}
			${heat > 0 ? capShape("heat", cap, 0, html`fill-opacity="${heat.toFixed(p)}" data-v="${opts.public ? shade : n}"`) : ""}
			${heat > 0 ? capShape("rim", cap, 0.5, html`stroke-opacity="${(0.15 + 0.6 * shade).toFixed(p)}"`) : ""}
			<text x="${lx}" y="${ly}">${cap.label}</text>
		</g>`;
	});

	return html`<svg
		class="kb"
		${opts.live ? raw("data-live") : ""}
		${opts.decorative ? "" : html`data-heat="${opts.public ? "levels" : "counts"}" data-max="${opts.public ? 1 : max}"`}
		viewBox="0 0 ${kb.width * U} ${kb.height * U}"
		${
			opts.decorative
				? raw('aria-hidden="true"')
				: raw('role="group" aria-label="Keyboard heatmap"')
		}
	>
		${keys}
	</svg>`;
}

export const PALETTES = ["grayscale", "viridis", "magma", "inferno", "plasma", "cividis"] as const;

/** Palette (and, on the private dashboard, scale) pickers. Hidden until app.js wires them up. */
function heatControls(publicPage: boolean): Raw {
	const label = (p: string) => p[0].toUpperCase() + p.slice(1);
	return html`<div class="heat-controls">
		<div class="legend-ramp">
			<span>fewer</span><span class="ramp" data-heat-ramp></span><span>more</span>
		</div>
		<div class="heat-pickers" data-heat-controls hidden>
			<label
				><span class="sr-only">Colours</span>
				<select data-heat-palette aria-label="Heatmap colours">
					${PALETTES.map((p) => html`<option value="${p}">${label(p)}</option>`)}
				</select></label
			>
			${
				publicPage
					? ""
					: html`<label
							><span class="sr-only">Scale</span>
							<select data-heat-scale aria-label="Heatmap scale">
								<option value="sqrt">Square root</option>
								<option value="linear">Linear</option>
								<option value="log">Log</option>
							</select></label
						>`
			}
		</div>
	</div>`;
}

function keyTable(counts: Map<string, number>, layout?: KeyboardLayout): Raw {
	const rows = [...counts.entries()].sort((a, b) => b[1] - a[1]);
	if (!rows.length) return html``;
	// Labels from the full-size board, so numpad counts still read as keys on a TKL layout.
	const fullBoard = board({ ...(layout ?? DEFAULT_LAYOUT), size: "full" });
	const label = new Map(fullBoard.caps.map((k) => [k.code, k.label || k.code]));
	return html`<details class="table-view">
		<summary>Show as table</summary>
		<div class="table-scroll">
			<table>
				<thead>
					<tr>
						<th>Key</th>
						<th>Code</th>
						<th class="r">Presses</th>
					</tr>
				</thead>
				<tbody>
					${rows.map(
						([code, n]) =>
							html`<tr>
								<td>${label.get(code) ?? code}</td>
								<td class="mono muted">${code}</td>
								<td class="r num">${full(n)}</td>
							</tr>`,
					)}
				</tbody>
			</table>
		</div>
	</details>`;
}

// ---------------------------------------------------------------------------
// Timeline: single-series columns, one baseline, recessive grid.

function niceMax(v: number): { max: number; step: number } {
	if (v <= 0) return { max: 4, step: 1 };
	const rough = v / 4;
	const mag = Math.max(1, 10 ** Math.floor(Math.log10(rough)));
	const step =
		[1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => s >= rough && Number.isInteger(s)) ??
		10 * mag; // whole key presses
	return { max: Math.ceil(v / step) * step, step };
}

function timeline(days: DayRow[]): Raw {
	const W = 1000;
	const H = 220;
	const left = 44;
	const bottom = 24;
	const top = 18;
	const plotW = W - left;
	const plotH = H - bottom - top;
	const peak = Math.max(...days.map((d) => d.keys));
	const { max, step } = niceMax(peak);
	const slot = plotW / days.length;
	const barW = Math.min(24, Math.max(2, slot - 2));
	const y = (v: number) => top + plotH - (v / max) * plotH;
	const r = Math.min(4, barW / 2);
	const peakIdx = days.findIndex((d) => d.keys === peak && peak > 0);

	const grid = [];
	for (let v = 0; v <= max; v += step) {
		grid.push(html`<line x1="${left}" x2="${W}" y1="${y(v)}" y2="${y(v)}" />`);
	}
	const ticks = [];
	for (let v = 0; v <= max; v += step) {
		ticks.push(
			html`<text x="${left - 8}" y="${y(v)}" text-anchor="end" dominant-baseline="central"
				>${compact(v)}</text
			>`,
		);
	}
	const labelEvery = Math.ceil(days.length / 8);
	const xLabels = days.map((d, i) =>
		(days.length - 1 - i) % labelEvery === 0
			? html`<text x="${left + slot * i + slot / 2}" y="${H - 6}" text-anchor="middle"
					>${shortDay(d.day)}</text
				>`
			: "",
	);

	const cols = days.map((d, i) => {
		const cx = left + slot * i + slot / 2;
		const x = cx - barW / 2;
		const h = (d.keys / max) * plotH;
		const base = top + plotH;
		const bar =
			h <= 0
				? ""
				: h < r
					? html`<rect class="bar" x="${x}" y="${base - h}" width="${barW}" height="${h}" />`
					: html`<path
							class="bar"
							d="M${x},${base} V${base - h + r} Q${x},${base - h} ${x + r},${base - h} H${x + barW - r} Q${x + barW},${base - h} ${x + barW},${base - h + r} V${base} Z"
						/>`;
		return html`<g
			class="col"
			tabindex="0"
			role="img"
			aria-label="${d.day}: ${full(d.keys)} keys"
			data-tip="${d.day}|${full(d.keys)} keys|${full(d.clicks)} clicks · ${full(d.scroll)} scroll"
		>
			<rect class="hit" x="${left + slot * i}" y="${top}" width="${slot}" height="${plotH}" />
			${bar}
			${i === peakIdx && days.length <= 90 ? html`<text class="end-label" x="${cx}" y="${base - h - 6}" text-anchor="middle">${compact(d.keys)}</text>` : ""}
		</g>`;
	});

	return html`<svg class="chart" viewBox="0 0 ${W} ${H}" role="group" aria-label="Keys per day">
		<g class="grid">${grid}</g>
		<g class="axis">${ticks}${xLabels}</g>
		${cols}
	</svg>`;
}

function shortDay(day: string): string {
	const d = new Date(`${day}T00:00:00Z`);
	return d.toLocaleDateString("en", { month: "short", day: "numeric", timeZone: "UTC" });
}

function dayTable(days: DayRow[]): Raw {
	return html`<details class="table-view">
		<summary>Show as table</summary>
		<div class="table-scroll">
			<table>
				<thead>
					<tr>
						<th>Day (UTC)</th>
						<th class="r">Keys</th>
						<th class="r">Clicks</th>
						<th class="r">Scroll</th>
						<th class="r">Mouse px</th>
					</tr>
				</thead>
				<tbody>
					${[...days].reverse().map(
						(d) =>
							html`<tr>
								<td class="num">${d.day}</td>
								<td class="r num">${full(d.keys)}</td>
								<td class="r num">${full(d.clicks)}</td>
								<td class="r num">${full(d.scroll)}</td>
								<td class="r num">${full(d.distance_px)}</td>
							</tr>`,
					)}
				</tbody>
			</table>
		</div>
	</details>`;
}

// ---------------------------------------------------------------------------
// Apps you type in (opt-in in the desktop app; private to the owner).

const APP_NAMES: Record<string, string> = {
	"applicationframehost.exe": "Store app",
	"brave.exe": "Brave",
	"chrome.exe": "Chrome",
	"code.exe": "VS Code",
	"cursor.exe": "Cursor",
	"devenv.exe": "Visual Studio",
	"discord.exe": "Discord",
	"excel.exe": "Excel",
	"explorer.exe": "File Explorer",
	"firefox.exe": "Firefox",
	"idea64.exe": "IntelliJ IDEA",
	"ms-teams.exe": "Teams",
	"msedge.exe": "Edge",
	"notepad.exe": "Notepad",
	"obsidian.exe": "Obsidian",
	"olk.exe": "Outlook",
	"outlook.exe": "Outlook",
	"powerpnt.exe": "PowerPoint",
	"slack.exe": "Slack",
	"windowsterminal.exe": "Windows Terminal",
	"winword.exe": "Word",
	unknown: "Unknown",
	"(other)": "Other apps",
};

export function appLabel(app: string): string {
	return Object.hasOwn(APP_NAMES, app) ? APP_NAMES[app] : app.replace(/\.exe$/, "");
}

const APP_ROWS = 10;

function appsPanel(d: Dashboard, days: number): Raw {
	const head = html`<div class="panel-head">
		<h2 id="h-apps">Apps you type in · last ${days} days</h2>
		<span class="muted">Only you can see this</span>
	</div>`;
	if (!d.apps.length) {
		return html`<section class="panel" aria-labelledby="h-apps">
			${head}
			<p class="muted note-top">
				${
					d.hasApps
						? "No app data in this range."
						: html`To see which programs you type in most, turn on
								<b class="ink">Track which apps you type in</b> in the keypulse app's settings. It's
								off by default. The app then sends how many keys you press in each program, never
								which keys.`
				}
			</p>
		</section>`;
	}
	const total = d.apps.reduce((s, r) => s + r.keys, 0);
	const shown: Array<AppRow & { label: string; more?: number }> = d.apps
		.slice(0, APP_ROWS)
		.map((r) => ({ ...r, label: appLabel(r.app) }));
	const rest = d.apps.slice(APP_ROWS);
	if (rest.length) {
		shown.push({
			app: "",
			label: `${rest.length} more app${rest.length === 1 ? "" : "s"}`,
			keys: rest.reduce((s, r) => s + r.keys, 0),
			more: rest.length,
		});
	}
	const max = Math.max(...shown.map((r) => r.keys));
	const pct = (n: number) => ((n / total) * 100).toFixed(n / total < 0.001 ? 2 : 1);
	return html`<section class="panel" aria-labelledby="h-apps">
		${head}
		<ol class="apps" aria-label="Keys per app">
			${shown.map(
				(r) =>
					html`<li
						tabindex="0"
						aria-label="${r.label}: ${full(r.keys)} keys, ${pct(r.keys)}%"
						data-tip="${r.label}|${full(r.keys)} keys|${pct(r.keys)}% of tracked keys${r.app && r.app !== r.label ? ` · ${r.app}` : ""}"
					>
						<span class="app-name ${r.more ? "muted" : ""}">${r.label}</span>
						<svg aria-hidden="true">
							<rect
								class="bar"
								x="0"
								y="0"
								height="10"
								rx="4"
								width="${((r.keys / max) * 100).toFixed(2)}%"
							/>
						</svg>
						<span class="r num">${compact(r.keys)}</span>
					</li>`,
			)}
		</ol>
		<details class="table-view">
			<summary>Show as table</summary>
			<div class="table-scroll">
				<table>
					<thead>
						<tr>
							<th>App</th>
							<th>Program</th>
							<th class="r">Keys</th>
							<th class="r">Share</th>
						</tr>
					</thead>
					<tbody>
						${d.apps.map(
							(r) =>
								html`<tr>
									<td>${appLabel(r.app)}</td>
									<td class="mono muted">${r.app}</td>
									<td class="r num">${full(r.keys)}</td>
									<td class="r num">${pct(r.keys)}%</td>
								</tr>`,
						)}
					</tbody>
				</table>
			</div>
		</details>
		<p class="muted note">
			Counts keys pressed while app tracking is on in the keypulse app, so it can add up to less
			than your total. <a href="/account#apps">Delete app history</a>
		</p>
	</section>`;
}

function devicesTable(devices: Device[]): Raw {
	if (!devices.length) return html`<p class="muted">No devices yet.</p>`;
	return html`<table>
		<thead>
			<tr>
				<th>Device</th>
				<th>App</th>
				<th class="r">Keys</th>
				<th class="r">Batches</th>
				<th>First seen</th>
				<th>Last sync</th>
			</tr>
		</thead>
		<tbody>
			${devices.map(
				(d) =>
					html`<tr>
						<td>${d.name}</td>
						<td class="mono muted">${d.app_version}</td>
						<td class="r num">${full(d.keys_total)}</td>
						<td class="r num">${full(d.batches)}</td>
						<td class="muted num">${isoDate(d.first_seen_at)}</td>
						<td class="muted" title="${new Date(d.last_seen_at).toISOString()}">
							${ago(d.last_seen_at)}
						</td>
					</tr>`,
			)}
		</tbody>
	</table>`;
}

// ---------------------------------------------------------------------------

export function devicesPage(
	devices: Device[],
	tokens: UploadToken[],
	origin: string,
	created?: { token: string; label: string },
): Raw {
	return html`<h1>Devices</h1>
		<p class="sub">
			Each keypulse install uploads with a token tied to your account. Revoking a token stops new
			uploads from it but keeps the data it already sent.
		</p>

		${
			created
				? html`<section class="panel" aria-labelledby="h-new">
						<div class="panel-head"><h2 id="h-new">New token · ${created.label}</h2></div>
						<p>Copy this now. It won't be shown again.</p>
						<div class="secret">
							<code id="new-token">${created.token}</code
							><button class="btn sm" type="button" data-copy="new-token">Copy</button>
						</div>
						<p class="muted mt14">
							In the keypulse app, open settings and paste it as the upload token. The endpoint is
							<span class="mono ink">${origin}/v1/ingest</span>.
						</p>
					</section>`
				: ""
		}

		<section class="panel" aria-labelledby="h-tokens">
			<div class="panel-head"><h2 id="h-tokens">Upload tokens</h2></div>
			<form method="post" action="/devices/tokens" class="row mb16">
				<label for="label" class="muted">Name</label>
				<input
					type="text"
					id="label"
					name="label"
					maxlength="60"
					placeholder="e.g. Desk PC"
					required
				/>
				<button class="btn primary" type="submit">Create token</button>
			</form>
			${
				tokens.length
					? html`<table>
							<thead>
								<tr>
									<th>Name</th>
									<th>Token</th>
									<th>Created</th>
									<th>Last used</th>
									<th></th>
								</tr>
							</thead>
							<tbody>
								${tokens.map(
									(t) =>
										html`<tr>
											<td>${t.label}</td>
											<td class="mono muted">kp_…${t.hint}</td>
											<td class="muted num">${isoDate(t.created_at)}</td>
											<td class="muted">${ago(t.last_used_at)}</td>
											<td class="r">
												<form
													class="inline"
													method="post"
													action="/devices/tokens/${t.id}/revoke"
													data-confirm="Revoke “${t.label}”? Uploads using it will stop."
												>
													<button class="btn quiet sm" type="submit">Revoke</button>
												</form>
											</td>
										</tr>`,
								)}
							</tbody>
						</table>`
					: html`<p class="muted">No active tokens.</p>`
			}
		</section>

		<section class="panel" aria-labelledby="h-devs">
			<div class="panel-head"><h2 id="h-devs">Devices that have uploaded</h2></div>
			${devicesTable(devices)}
		</section>`;
}

export function accountPage(
	session: Session,
	profile: ProfileSettings,
	origin: string,
	flash: { message: string; ok: boolean } | null,
	apps: { hasData: boolean; deleted: boolean },
	danger: DangerState = { hasData: false, cleared: false, mismatch: false },
): Raw {
	const u = session.user;
	return html`<div class="row profile">
			${avatar(session, "lg")}
			<div>
				<h1>${u.name ?? u.email ?? u.sub}</h1>
				<div class="muted">${u.email ?? ""}</div>
			</div>
		</div>
		${profilePanel(profile, origin, flash)} ${appsAccountPanel(apps)} ${dangerPanel(danger)}`;
}

/** What the user types to confirm "Clear all data". Compared trimmed and lowercased. */
export const CLEAR_PHRASE = "delete";

export interface DangerState {
	hasData: boolean;
	cleared: boolean;
	/** The last attempt was sent without the confirmation phrase. */
	mismatch: boolean;
}

function dangerPanel(d: DangerState): Raw {
	return html`<section class="panel danger" id="danger" aria-labelledby="h-danger">
		<div class="panel-head"><h2 id="h-danger">Danger zone</h2></div>
		${d.cleared ? html`<p class="notice ok" role="status">All your data was deleted.</p>` : ""}
		${
			d.mismatch
				? html`<p class="notice bad" role="alert">
						Nothing was deleted. Type <b class="mono">${CLEAR_PHRASE}</b> to confirm.
					</p>`
				: ""
		}
		<div class="danger-row">
			<div>
				<b class="ink">Clear all data</b>
				<p class="hint">
					Permanently deletes every count you've uploaded: keys, clicks, scroll, mouse travel, the
					heatmap, your timeline, app history and the device list. Your account, handle, profile
					settings and upload tokens stay, so connected apps keep uploading and start a fresh
					history. The keypulse app's own local stats aren't touched. This can't be undone.
				</p>
			</div>
			${
				d.hasData
					? html`<form method="post" action="/account/data/delete" class="danger-form">
							<label class="field"
								><span class="muted"
									>Type <b class="mono ink">${CLEAR_PHRASE}</b> to confirm</span
								><input
									type="text"
									name="confirm"
									required
									autocomplete="off"
									spellcheck="false"
							/></label>
							<button class="btn danger" type="submit">Clear all data</button>
						</form>`
					: html`<p class="muted note">No uploaded data stored.</p>`
			}
		</div>
	</section>`;
}

function appsAccountPanel(apps: { hasData: boolean; deleted: boolean }): Raw {
	return html`<section class="panel" id="apps" aria-labelledby="h-apps-account">
		<div class="panel-head"><h2 id="h-apps-account">Apps you type in</h2></div>
		${apps.deleted ? html`<p class="notice ok" role="status">App history deleted.</p>` : ""}
		<p class="hint">
			The keypulse app can send how many keys you press in each program, by program name (e.g.
			<span class="mono">code.exe</span>). It's off until you turn on
			<b class="ink">Track which apps you type in</b> in the app's settings. Turning it off there
			stops it straight away, including for batches still waiting to upload. Only you see this data,
			on your overview. It's never on your public profile.
		</p>
		${
			apps.hasData
				? html`<form
						method="post"
						action="/account/apps/delete"
						class="row mt14"
						data-confirm="Delete all your per-app counts? Your key, click and scroll totals stay. If tracking is still on in the app, new uploads will start a fresh history."
					>
						<button class="btn" type="submit">Delete app history</button>
					</form>`
				: html`<p class="muted note">No app data stored.</p>`
		}
	</section>`;
}

export function notFound(): Raw {
	return html`<div class="empty">
		<h1>Not found</h1>
		<p><a href="/">Back to overview</a></p>
	</div>`;
}

// ---------------------------------------------------------------------------
// Desktop app sign-in

export function connectConsent(p: ConnectParams, session: Session): Raw {
	const who = session.user.email ?? session.user.name ?? session.user.sub;
	const hidden = (name: string, value: string | null) =>
		value === null ? "" : html`<input type="hidden" name="${name}" value="${value}" />`;
	return html`<section class="hero">
		<div class="connect">
			<div class="connect-mark" aria-hidden="true">${raw(ICON_INLINE("brand-mark"))}</div>
			<h1 class="h-sm">Connect keypulse on <b>${p.device_name}</b> to your account?</h1>
			<p>
				Signed in as ${who}. The app will upload its key and mouse counts to your dashboard. Only
				allow this if you just started sign-in from the keypulse app.
			</p>
			<form method="post" action="/app/connect" class="row connect-actions">
				${hidden("redirect_uri", p.redirect_uri)} ${hidden("state", p.state)}
				${hidden("code_challenge", p.code_challenge)} ${hidden("code_challenge_method", "S256")}
				${hidden("device_name", p.device_name)} ${hidden("device_id", p.device_id)}
				<button class="btn quiet" type="submit" name="decision" value="cancel">Cancel</button>
				<button class="btn primary" type="submit" name="decision" value="allow">Allow</button>
			</form>
		</div>
	</section>`;
}

export function connectError(message: string): Raw {
	return html`<section class="hero">
		<div>
			<h1 class="h-sm">Can't connect the app</h1>
			<p>${message} Start sign-in again from the keypulse app.</p>
			<a class="btn" href="/">Go to keypulse</a>
		</div>
	</section>`;
}

// ---------------------------------------------------------------------------
// Public profiles

const LEVELS: Array<[value: ProfileSettings["visibility"], label: string, detail: string]> = [
	[
		"private",
		"Private",
		"No public page. Your handle shows the same \u201cnot found\u201d page as one that doesn\u2019t exist.",
	],
	[
		"counts",
		"Counts",
		"Shows @handle and your all-time keys, clicks, scroll and mouse distance, rounded and as of your latest upload.",
	],
	[
		"heatmap",
		"Counts and heatmap",
		"Also shows a shaded keyboard of which keys you use most. No exact numbers, but it reveals typing habits.",
	],
];

function profilePanel(
	profile: ProfileSettings,
	origin: string,
	flash: { message: string; ok: boolean } | null,
): Raw {
	const publicUrl = profile.handle ? `${origin}/@${profile.handle}` : null;
	return html`<section class="panel" id="profile" aria-labelledby="h-profile">
		<div class="panel-head">
			<h2 id="h-profile">Public profile</h2>
			${
				publicUrl && profile.visibility !== "private"
					? html`<a class="muted" href="${publicUrl}">View public page</a>`
					: ""
			}
		</div>
		${flash ? html`<p class="notice ${flash.ok ? "ok" : "bad"}" role="status">${flash.message}</p>` : ""}
		<form method="post" action="/account/profile" class="profile-form">
			<label class="field">
				<span class="muted">Handle</span>
				<span class="handle-input"
					><span class="at">@</span
					><input
						type="text"
						name="handle"
						value="${profile.handle ?? ""}"
						maxlength="30"
						autocomplete="off"
						spellcheck="false"
						placeholder="your_handle"
				/></span>
				<span class="hint"
					>3–30 lowercase letters, digits or underscores. You can change it once a day. The old
					handle stops working straight away (no redirect) and anyone can claim it.</span
				>
			</label>
			<fieldset class="levels">
				<legend class="muted">Who can see what</legend>
				${LEVELS.map(
					([value, label, detail]) =>
						html`<label class="level">
							<input
								type="radio"
								name="visibility"
								value="${value}"
								${profile.visibility === value ? raw("checked") : ""}
							/>
							<span><b>${label}</b><span class="hint">${detail}</span></span>
						</label>`,
				)}
			</fieldset>
			<fieldset class="keyboard">
				<legend class="muted">Your keyboard</legend>
				<div class="row kb-pickers">
					<label class="field"
						><span class="muted">Shape</span>
						<select name="keyboard_shape">
							${Object.entries(SHAPES).map(
								([value, label]) =>
									html`<option
										value="${value}"
										${profile.layout.shape === value ? raw("selected") : ""}
									>
										${label}
									</option>`,
							)}
						</select></label
					>
					<label class="field"
						><span class="muted">Size</span>
						<select name="keyboard_size">
							${Object.entries(SIZES).map(
								([value, label]) =>
									html`<option
										value="${value}"
										${profile.layout.size === value ? raw("selected") : ""}
									>
										${label}
									</option>`,
							)}
						</select></label
					>
					<label class="field"
						><span class="muted">Key labels</span>
						<select name="keyboard_legend">
							${Object.entries(LEGENDS).map(
								([value, { name }]) =>
									html`<option
										value="${value}"
										${profile.layout.legend === value ? raw("selected") : ""}
									>
										${name}
									</option>`,
							)}
						</select></label
					>
				</div>
				<div class="kb-preview" data-kb-preview data-legends="${JSON.stringify(legendLabels())}">
					${(Object.keys(SHAPES) as Shape[]).flatMap((shape) =>
						(Object.keys(SIZES) as Size[]).map(
							(size) =>
								html`<div
									data-shape="${shape}"
									data-size="${size}"
									${
										shape === profile.layout.shape && size === profile.layout.size
											? ""
											: raw("hidden")
									}
								>
									${keyboardSvg(new Map(), {
										decorative: true,
										layout: { shape, size, legend: profile.layout.legend },
									})}
								</div>`,
						),
					)}
				</div>
				<span class="hint"
					>How your heatmap is drawn, on your dashboard and your public page. The preview follows
					your picks; Save to apply them. keypulse counts physical keys, so this redraws your
					existing data without changing what's recorded.</span
				>
			</fieldset>
			<p class="hint">
				Never shown publicly: your name, email, picture, devices, the apps you type in, a per-day
				breakdown or your timeline. Anything you share can be copied while it’s public; switching
				back to private can’t recall those copies.
			</p>
			<div class="row"><button class="btn primary" type="submit">Save</button></div>
		</form>
	</section>`;
}

/** Key labels by legend, then ANSI or ISO, then code, so app.js can relabel the account preview live. */
function legendLabels(): Record<string, Record<string, Record<string, string>>> {
	const out: Record<string, Record<string, Record<string, string>>> = {};
	for (const legend of Object.keys(LEGENDS) as Legend[]) {
		out[legend] = {};
		// Some codes differ by shape: Backslash is "\" on ANSI but "#" on ISO.
		for (const shape of ["ansi", "iso"] as const)
			out[legend][shape] = Object.fromEntries(
				board({ shape, size: "full", legend }).caps.map((cap) => [cap.code, cap.label]),
			);
	}
	return out;
}

const HEATMAP_FLOOR = 10_000;

/** The public /@handle page. Rendered without a session so every viewer gets the same page. */
export function publicProfile(
	handle: string,
	level: "counts" | "heatmap",
	p: PublicProfile,
	layout: KeyboardLayout = DEFAULT_LAYOUT,
): Raw {
	const t = p.totals;
	const pub = (label: string, value: string, note = "") =>
		html`<div class="tile">
			<div class="label">${label}</div>
			<div class="value num">${value}</div>
			${note ? html`<div class="delta">${note}</div>` : ""}
		</div>`;
	return html`<div class="public-head">
			<h1>@${handle}</h1>
			<p class="sub">All-time totals on keypulse, as of the latest upload.</p>
		</div>
		<div class="tiles">
			${pub("Keys", rounded(t.keys))} ${pub("Clicks", rounded(t.clicks))}
			${pub("Scroll notches", rounded(t.scroll))}
			${pub("Mouse travel", distance(t.distance_px), `at an average ${AVG_PPI} PPI`)}
		</div>
		${
			level === "heatmap"
				? html`<section class="panel" aria-labelledby="h-heat">
						<div class="panel-head">
							<h2 id="h-heat">Keyboard heatmap</h2>
							${heatControls(true)}
						</div>
						${
							p.keys && p.keysTotal >= HEATMAP_FLOOR
								? keyboardSvg(p.keys, { public: true, layout })
								: html`<p class="empty">Not enough data yet.</p>`
						}
					</section>`
				: ""
		}
		<p class="muted note">Counts only. keypulse never records what anyone types.</p>`;
}
