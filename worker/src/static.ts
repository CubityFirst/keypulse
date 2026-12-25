// Served at /static/*. Kept inline so the Worker has no build step for assets.

// The switch-pulse mark, same shapes as assets/icon.svg in the app.
const ICON_PATHS = `<path d="M32 256H112A16 16 0 0 0 128 240V208A80 80 0 0 1 208 128H304A80 80 0 0 1 384 208V240A16 16 0 0 0 400 256H480V128A96 96 0 0 0 384 32H128A96 96 0 0 0 32 128Z"/><path d="M32 320H112A80 80 0 0 0 192 240V208A16 16 0 0 1 208 192H304A16 16 0 0 1 320 208V240A80 80 0 0 0 400 320H480V384A96 96 0 0 1 384 480H128A96 96 0 0 1 32 384Z"/>`;

/** Inline mark for page markup; takes the surrounding text colour. */
export const ICON_INLINE = (cls: string) =>
	`<svg class="${cls}" viewBox="0 0 512 512" fill="currentColor" aria-hidden="true" focusable="false">${ICON_PATHS}</svg>`;

/** Standalone favicon; follows the browser's light/dark scheme. */
export const FAVICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" fill="#111"><style>@media (prefers-color-scheme: dark) { svg { fill: #f0f0f0 } }</style>${ICON_PATHS}</svg>`;

export const CSS = String.raw`
:root {
	color-scheme: dark light;
	--bg: oklch(0.145 0 0);
	--key: oklch(0.19 0 0);
	--key-hover: oklch(0.22 0 0);
	--edge: oklch(1 0 0 / 0.07);
	--edge-strong: oklch(1 0 0 / 0.14);
	--label: oklch(0.52 0 0);
	--text: oklch(0.94 0 0);
	--dim: oklch(0.62 0 0);
	--track: oklch(1 0 0 / 0.08);
	--glow: oklch(1 0 0 / 0.2);
	--glow-edge: oklch(1 0 0 / 0.7);
	--glow-text: oklch(1 0 0);
	--bar: oklch(0.9 0 0);
	--halo: 0 0 32px oklch(1 0 0 / 0.05);
	--danger: oklch(0.7 0.17 25);
	--danger-edge: oklch(0.7 0.17 25 / 0.45);
	--sans: ui-sans-serif, system-ui, "Segoe UI Variable Text", "Segoe UI", sans-serif;
	--mono: ui-monospace, "Cascadia Mono", "SF Mono", Consolas, monospace;
}
@media (prefers-color-scheme: light) {
	:root {
		--bg: oklch(0.975 0 0);
		--key: oklch(1 0 0);
		--key-hover: oklch(0.96 0 0);
		--edge: oklch(0 0 0 / 0.11);
		--edge-strong: oklch(0 0 0 / 0.2);
		--label: oklch(0.55 0 0);
		--text: oklch(0.18 0 0);
		--dim: oklch(0.48 0 0);
		--track: oklch(0 0 0 / 0.08);
		--glow: oklch(0 0 0 / 0.1);
		--glow-edge: oklch(0 0 0 / 0.65);
		--glow-text: oklch(0 0 0);
		--bar: oklch(0.25 0 0);
		--halo: 0 1px 2px oklch(0 0 0 / 0.04);
		--danger: oklch(0.52 0.19 27);
		--danger-edge: oklch(0.52 0.19 27 / 0.4);
	}
}
* { box-sizing: border-box; }
html { background: var(--bg); color: var(--text); font: 400 14px/1.5 var(--sans); -webkit-font-smoothing: antialiased; }
body { margin: 0; min-height: 100vh; display: flex; flex-direction: column; }
a { color: inherit; text-decoration-color: var(--edge-strong); text-underline-offset: 3px; }
a:hover { text-decoration-color: currentColor; }
:focus-visible { outline: 1px solid var(--glow-edge); outline-offset: 2px; border-radius: 4px; }

.top { display: flex; align-items: center; gap: 24px; padding: 14px 28px; border-bottom: 1px solid var(--edge); }
@media (max-width: 760px) { .top { flex-wrap: wrap; gap: 12px 16px; padding: 12px 16px; } }
.brand { font-weight: 650; font-size: 15px; letter-spacing: -0.01em; text-decoration: none; display: flex; align-items: center; gap: 10px; }
.brand-mark { width: 18px; height: 18px; flex: none; }
.nav { display: flex; gap: 4px; flex: 1; }
.nav a { text-decoration: none; color: var(--dim); padding: 4px 10px; border-radius: 6px; font-weight: 500; font-size: 13px; }
.nav a:hover { color: var(--text); background: var(--track); }
.nav a[aria-current="page"] { color: var(--text); background: var(--track); }
.who { display: flex; align-items: center; gap: 10px; font-size: 13px; color: var(--dim); }
.avatar { position: relative; width: 26px; height: 26px; border-radius: 50%; overflow: hidden; background: var(--key); border: 1px solid var(--edge); flex: none; display: grid; place-items: center; font-size: 11px; font-weight: 600; color: var(--dim); }
.avatar img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
.avatar.lg { width: 56px; height: 56px; font-size: 20px; }

main { width: 100%; max-width: 1120px; margin: 0 auto; padding: 32px 28px 64px; flex: 1; }
h1 { font-size: 22px; font-weight: 600; letter-spacing: -0.015em; margin: 0 0 4px; }
h2 { font-size: 13px; font-weight: 500; color: var(--dim); margin: 0; text-transform: uppercase; letter-spacing: 0.06em; }
.sub { color: var(--dim); margin: 0 0 28px; }
.muted { color: var(--dim); }
.mono { font-family: var(--mono); font-size: 12.5px; }
.num { font-variant-numeric: tabular-nums; }

.panel { background: var(--key); border: 1px solid var(--edge); border-radius: 12px; padding: 20px; box-shadow: var(--halo); margin-bottom: 20px; }
.panel-head { display: flex; align-items: baseline; justify-content: space-between; gap: 16px; margin-bottom: 16px; flex-wrap: wrap; }

.filters { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-bottom: 20px; }
.seg { display: inline-flex; border: 1px solid var(--edge); border-radius: 8px; padding: 2px; background: var(--key); }
.seg a { text-decoration: none; padding: 3px 10px; border-radius: 6px; font-size: 12.5px; color: var(--dim); font-weight: 500; }
.seg a[aria-current="true"] { background: var(--track); color: var(--text); }

.tiles { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin-bottom: 20px; }
@media (max-width: 760px) { .tiles { grid-template-columns: repeat(2, 1fr); } }
.tile { background: var(--key); border: 1px solid var(--edge); border-radius: 12px; padding: 16px 18px; box-shadow: var(--halo); }
.tile .label { font-size: 11px; font-weight: 500; color: var(--dim); }
.tile .value { font: 600 22px/1.3 var(--mono); letter-spacing: -0.02em; margin-top: 4px; }
.tile .delta { font-size: 12px; color: var(--dim); margin-top: 2px; }

.kb { width: 100%; height: auto; display: block; }
.kb .cap .base { fill: var(--bg); stroke: var(--edge); stroke-width: 1; }
.kb .cap .heat { fill: var(--glow-text); }
.kb .cap .rim { fill: none; stroke: var(--glow-edge); stroke-width: 1; }
.kb .cap text { fill: var(--label); font: 500 10.5px var(--sans); text-anchor: middle; dominant-baseline: central; pointer-events: none; }
.kb .cap.warm text { fill: var(--text); font-weight: 600; }
.kb .cap.hot text { fill: var(--bg); }
.kb .cap:hover .base, .kb .cap:focus .base { stroke: var(--glow-edge); }
.kb .cap { outline: none; }
.kb .cap.top .base { filter: drop-shadow(0 0 6px var(--glow)); }
/* Live keyboard: the pressed key glows in fast and fades out slowly, like the app. */
.kb .cap .glow { fill: var(--glow); stroke: var(--glow-edge); stroke-width: 1; opacity: 0; transition: opacity 850ms cubic-bezier(0.2, 0.7, 0.3, 1); filter: drop-shadow(0 0 6px var(--glow)); }
.kb .cap text { transition: fill 850ms cubic-bezier(0.2, 0.7, 0.3, 1); }
.kb .cap.lit .glow { opacity: 1; transition-duration: 60ms; }
.kb .cap.lit text { fill: var(--glow-text); transition-duration: 60ms; }
@media (prefers-reduced-motion: reduce) { .kb .cap .glow, .kb .cap text { transition-duration: 0ms !important; } }
.legend-ramp { display: flex; align-items: center; gap: 8px; font-size: 11.5px; color: var(--dim); }
.legend-ramp .ramp { width: 120px; height: 8px; border-radius: 4px; border: 1px solid var(--edge); background: linear-gradient(90deg, var(--bg), var(--glow-text)); }

.chart { width: 100%; height: auto; display: block; overflow: visible; }
.chart .grid line { stroke: var(--track); stroke-width: 1; shape-rendering: crispEdges; }
.chart .axis text { fill: var(--dim); font: 400 11px var(--sans); }
.chart .bar { fill: var(--bar); }
.chart .hit { fill: transparent; }
.chart .col:hover .bar, .chart .col:focus .bar { fill: var(--glow-text); filter: drop-shadow(0 0 6px var(--glow-edge)); }
.chart .col { outline: none; }
.chart .end-label { fill: var(--text); font: 500 11px var(--mono); }

#tip { position: fixed; z-index: 10; pointer-events: none; background: var(--key); border: 1px solid var(--edge-strong); border-radius: 8px; padding: 6px 10px; font-size: 12px; box-shadow: 0 8px 24px oklch(0 0 0 / 0.25); white-space: pre; opacity: 0; transition: opacity 80ms; }
#tip.on { opacity: 1; }
#tip b { font-family: var(--mono); font-weight: 600; }

details.table-view { margin-top: 14px; font-size: 12.5px; }
details.table-view summary { cursor: pointer; color: var(--dim); }
table { width: 100%; border-collapse: collapse; font-size: 13px; }
th { text-align: left; font-weight: 500; color: var(--dim); font-size: 11.5px; padding: 6px 10px; border-bottom: 1px solid var(--edge); }
td { padding: 9px 10px; border-bottom: 1px solid var(--edge); vertical-align: middle; }
tr:last-child td { border-bottom: 0; }
td.r, th.r { text-align: right; }
.table-scroll { max-height: 320px; overflow: auto; }

.btn { appearance: none; font: 500 13px var(--sans); color: var(--text); background: var(--key-hover); border: 1px solid var(--edge-strong); border-radius: 8px; padding: 7px 14px; cursor: pointer; text-decoration: none; display: inline-flex; align-items: center; gap: 8px; }
.btn:hover { border-color: var(--glow-edge); box-shadow: 0 0 16px var(--glow); }
.btn.primary { background: var(--text); color: var(--bg); border-color: var(--text); }
.btn.quiet { background: transparent; color: var(--dim); }
.btn.quiet:hover { color: var(--text); }
.btn.sm { padding: 4px 10px; font-size: 12px; }
input[type=text] { font: 400 13px var(--sans); color: var(--text); background: var(--bg); border: 1px solid var(--edge-strong); border-radius: 8px; padding: 7px 10px; min-width: 220px; }
input[type=text]:focus { outline: none; border-color: var(--glow-edge); box-shadow: 0 0 0 3px var(--glow); }
form.inline { display: inline; margin: 0; }
.row { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
.row.center { justify-content: center; }

.secret { display: flex; gap: 8px; align-items: center; background: var(--bg); border: 1px solid var(--glow-edge); border-radius: 8px; padding: 10px 12px; box-shadow: 0 0 24px var(--glow); }
.secret code { flex: 1; font: 500 13px var(--mono); word-break: break-all; user-select: all; }
.notice { border: 1px solid var(--edge-strong); border-radius: 10px; padding: 12px 14px; color: var(--dim); font-size: 13px; }

.hero { min-height: calc(100vh - 140px); display: grid; place-items: center; text-align: center; }
.hero > div { width: min(680px, 100%); }
.hero h1 { font-size: 40px; letter-spacing: -0.03em; margin-bottom: 8px; }
.hero p { color: var(--dim); max-width: 420px; margin: 0 auto 28px; }
.hero .kb { max-width: 680px; margin: 0 auto 36px; opacity: 0.9; }
.empty { text-align: center; padding: 40px 20px; color: var(--dim); }
.h-sm, .hero h1.h-sm { font-size: 24px; letter-spacing: -0.015em; }
.mb16 { margin-bottom: 16px; }
.mt14 { margin-top: 14px; }
.ink { color: var(--text); }
.profile { gap: 16px; margin-bottom: 28px; }
.note { margin: 14px 0 0; font-size: 12.5px; }
summary { cursor: pointer; }
.connect { max-width: 460px; }
.connect h1 { margin-bottom: 12px; line-height: 1.35; }
.connect h1 b { font-weight: 650; }
.connect-mark .brand-mark { width: 22px; height: 22px; }
.connect-mark { width: 44px; height: 44px; margin: 0 auto 20px; border-radius: 12px; border: 1px solid var(--edge-strong); display: grid; place-items: center; background: var(--key); box-shadow: 0 0 24px var(--glow); }
.connect-actions { justify-content: center; }
.profile-form { display: grid; gap: 18px; max-width: 620px; }
.field { display: grid; gap: 6px; }
.hint { display: block; color: var(--dim); font-size: 12.5px; line-height: 1.45; }
.handle-input { display: inline-flex; align-items: center; border: 1px solid var(--edge-strong); border-radius: 8px; background: var(--bg); width: fit-content; }
.handle-input:focus-within { border-color: var(--glow-edge); box-shadow: 0 0 0 3px var(--glow); }
.handle-input .at { padding-left: 10px; color: var(--dim); font-family: var(--mono); }
.handle-input input { border: 0; background: transparent; box-shadow: none; padding-left: 2px; font-family: var(--mono); }
.handle-input input:focus { box-shadow: none; }
fieldset.levels { border: 0; padding: 0; margin: 0; display: grid; gap: 8px; }
fieldset.levels legend { padding: 0; margin-bottom: 8px; }
.level { display: flex; gap: 10px; align-items: flex-start; border: 1px solid var(--edge); border-radius: 10px; padding: 10px 12px; cursor: pointer; }
.level:has(input:checked) { border-color: var(--glow-edge); box-shadow: 0 0 16px var(--glow); }
.level input { margin-top: 3px; accent-color: var(--text); }
.level b { font-weight: 600; }
fieldset.keyboard { border: 0; padding: 0; margin: 0; display: grid; gap: 10px; }
fieldset.keyboard legend { padding: 0; margin-bottom: 8px; }
.kb-pickers { gap: 12px; align-items: flex-start; }
.kb-pickers select { font: 500 13px var(--sans); color: var(--text); background: var(--bg); border: 1px solid var(--edge-strong); border-radius: 8px; padding: 7px 10px; cursor: pointer; }
.kb-pickers select:focus-visible { border-color: var(--glow-edge); outline: none; box-shadow: 0 0 0 3px var(--glow); }
.kb-preview { border: 1px solid var(--edge); border-radius: 10px; padding: 10px; }
.notice.ok { color: var(--text); }
.notice.bad { color: var(--text); border-color: var(--glow-edge); }
.panel.danger { border-color: var(--danger-edge); }
.panel.danger h2 { color: var(--danger); }
.danger-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 20px; align-items: end; }
.danger-row .hint { margin: 4px 0 0; max-width: 560px; }
.danger-form { display: grid; gap: 10px; justify-items: start; }
.btn.danger { color: var(--danger); border-color: var(--danger-edge); background: transparent; }
.btn.danger:hover { background: var(--danger); color: var(--bg); border-color: var(--danger); box-shadow: none; }
@media (max-width: 640px) { .danger-row { grid-template-columns: 1fr; } }
.public-head { margin-bottom: 8px; }
.public-head h1 { font: 650 28px/1.2 var(--mono); letter-spacing: -0.02em; }
.heat-controls { display: flex; align-items: center; gap: 14px; flex-wrap: wrap; }
.heat-pickers { display: flex; gap: 6px; }
.heat-pickers[hidden] { display: none; }
.heat-pickers select { font: 500 12.5px var(--sans); color: var(--text); background: var(--key-hover); border: 1px solid var(--edge-strong); border-radius: 7px; padding: 4px 8px; cursor: pointer; }
.heat-pickers select:hover, .heat-pickers select:focus-visible { border-color: var(--glow-edge); outline: none; box-shadow: 0 0 12px var(--glow); }
.sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; border: 0; }
.apps { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
.apps li { display: grid; grid-template-columns: minmax(110px, 200px) 1fr 72px; align-items: center; gap: 16px; padding: 6px 8px; margin: 0 -8px; border-radius: 6px; outline: none; }
.apps li:hover, .apps li:focus-visible { background: var(--track); }
.apps .app-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.apps svg { width: 100%; height: 10px; display: block; overflow: visible; }
.apps .bar { fill: var(--bar); }
.apps li:hover .bar, .apps li:focus-visible .bar { fill: var(--glow-text); }
.apps .r { text-align: right; }
.note-top { margin: 0; font-size: 13px; max-width: 620px; }
footer { padding: 18px 28px; border-top: 1px solid var(--edge); color: var(--label); font-size: 12px; display: flex; justify-content: space-between; }
`;

export const JS = String.raw`
(() => {
	// Avatar fallback: the picture URL may 404, keep the initials underneath.
	for (const img of document.querySelectorAll("img[data-avatar]")) {
		const drop = () => img.remove();
		if (img.complete && img.naturalWidth === 0) drop();
		else img.addEventListener("error", drop);
	}

	// Live keyboard: light the key under each press. Purely visual; nothing is stored or sent.
	const live = document.querySelector("svg.kb[data-live]");
	if (live) {
		const caps = new Map([...live.querySelectorAll("[data-code]")].map((g) => [g.dataset.code, g]));
		const held = new Set();
		const noScroll = new Set(["Space", "ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"]);
		document.addEventListener("keydown", (e) => {
			const cap = caps.get(e.code);
			if (!cap) return;
			if (noScroll.has(e.code) && document.activeElement === document.body) e.preventDefault();
			held.add(e.code);
			cap.classList.add("lit");
		});
		const release = (code) => {
			held.delete(code);
			caps.get(code)?.classList.remove("lit");
		};
		document.addEventListener("keyup", (e) => {
			release(e.code);
			// Windows only reports PrintScreen on keyup: flash it.
			if (e.code === "PrintScreen") {
				const cap = caps.get(e.code);
				cap?.classList.add("lit");
				setTimeout(() => cap?.classList.remove("lit"), 80);
			}
		});
		// Keys released while the window is unfocused never fire keyup.
		window.addEventListener("blur", () => [...held].forEach(release));
	}

	// Heatmap colours and scale. Choices persist in localStorage; nothing leaves the browser.
	const PALETTES = {
		viridis: ["#440154", "#482475", "#414487", "#355f8d", "#2a788e", "#21918c", "#22a884", "#44bf70", "#7ad151", "#bddf26", "#fde725"],
		magma: ["#000004", "#140e36", "#3b0f70", "#641a80", "#8c2981", "#b73779", "#de4968", "#f7705c", "#fe9f6d", "#fecf92", "#fcfdbf"],
		inferno: ["#000004", "#160b39", "#420a68", "#6a176e", "#932667", "#bc3754", "#dd513a", "#f37819", "#fca50a", "#f6d746", "#fcffa4"],
		plasma: ["#0d0887", "#41049d", "#6a00a8", "#8f0da4", "#b12a90", "#cc4778", "#e16462", "#f2844b", "#fca636", "#fcce25", "#f0f921"],
		cividis: ["#00224e", "#123570", "#35456c", "#4f576c", "#666970", "#7d7c78", "#948f78", "#aea371", "#c8b866", "#e5cf52", "#fee838"],
	};
	const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
	const lerpColor = (stops, t) => {
		const x = Math.min(1, Math.max(0, t)) * (stops.length - 1);
		const i = Math.min(stops.length - 2, Math.floor(x));
		const a = hex(stops[i]), b = hex(stops[i + 1]), f = x - i;
		return a.map((v, k) => Math.round(v + (b[k] - v) * f));
	};
	const luminance = (rgb) => {
		const [r, g, b] = rgb.map((v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; });
		return 0.2126 * r + 0.7152 * g + 0.0722 * b;
	};
	// Pick whichever of near-black / white text has more contrast on the fill.
	const inkFor = (rgb) => { const y = luminance(rgb); return (1.05 / (y + 0.05)) > ((y + 0.05) / 0.05) ? "#fff" : "#0b0b0b"; };
	const SCALES = {
		sqrt: (n, max) => Math.sqrt(n / max),
		linear: (n, max) => n / max,
		log: (n, max) => Math.log1p(n) / Math.log1p(max),
	};
	const read = (k, fallback, allowed) => { try { const v = localStorage.getItem(k); return v && allowed.includes(v) ? v : fallback; } catch { return fallback; } };
	const write = (k, v) => { try { localStorage.setItem(k, v); } catch {} };

	function paintHeatmaps() {
		const palette = read("kp_heat_palette", "grayscale", ["grayscale", ...Object.keys(PALETTES)]);
		const scale = read("kp_heat_scale", "sqrt", Object.keys(SCALES));
		for (const svg of document.querySelectorAll("svg.kb[data-heat]")) {
			const counts = svg.dataset.heat === "counts";
			const max = Number(svg.dataset.max) || 1;
			for (const rect of svg.querySelectorAll(".heat")) {
				const g = rect.parentNode;
				const v = Number(rect.dataset.v) || 0;
				const t = counts ? SCALES[scale](v, max) : v; // public pages only carry quantised levels
				const text = g.querySelector("text");
				const rim = g.querySelector(".rim");
				if (palette === "grayscale") {
					const heat = 0.06 + 0.86 * t;
					rect.style.fill = "";
					rect.style.fillOpacity = String(heat);
					if (rim) { rim.style.display = ""; rim.style.strokeOpacity = String(0.15 + 0.6 * t); }
					text.style.fill = "";
					g.classList.toggle("hot", heat > 0.45);
				} else {
					const rgb = lerpColor(PALETTES[palette], 0.08 + 0.92 * t); // keep used keys off the darkest stop
					rect.style.fill = "rgb(" + rgb.join(",") + ")";
					rect.style.fillOpacity = "1";
					if (rim) rim.style.display = "none";
					text.style.fill = inkFor(rgb);
				}
			}
		}
		for (const ramp of document.querySelectorAll("[data-heat-ramp]")) {
			ramp.style.background = palette === "grayscale" ? "" : "linear-gradient(90deg, " + PALETTES[palette].join(", ") + ")";
		}
		for (const sel of document.querySelectorAll("select[data-heat-palette]")) sel.value = palette;
		for (const sel of document.querySelectorAll("select[data-heat-scale]")) sel.value = scale;
	}
	if (document.querySelector("svg.kb[data-heat]")) {
		for (const box of document.querySelectorAll("[data-heat-controls]")) box.hidden = false;
		for (const sel of document.querySelectorAll("select[data-heat-palette]")) sel.addEventListener("change", () => { write("kp_heat_palette", sel.value); paintHeatmaps(); });
		for (const sel of document.querySelectorAll("select[data-heat-scale]")) sel.addEventListener("change", () => { write("kp_heat_scale", sel.value); paintHeatmaps(); });
		paintHeatmaps();
	}

	// Account keyboard preview: follow the shape, size and key-label pickers before saving
	const kbPreview = document.querySelector("[data-kb-preview]");
	const kbForm = kbPreview && kbPreview.closest("form");
	if (kbForm) {
		const legends = JSON.parse(kbPreview.dataset.legends);
		const shapeSel = kbForm.elements.keyboard_shape;
		const sizeSel = kbForm.elements.keyboard_size;
		const legendSel = kbForm.elements.keyboard_legend;
		const update = () => {
			const legend = legends[legendSel.value] || {};
			for (const box of kbPreview.querySelectorAll("[data-shape]")) {
				box.hidden = box.dataset.shape !== shapeSel.value || box.dataset.size !== sizeSel.value;
				const labels = legend[box.dataset.shape.startsWith("iso") ? "iso" : "ansi"] || {};
				for (const g of box.querySelectorAll("g[data-code]")) {
					const text = g.querySelector("text");
					if (text && g.dataset.code in labels) text.textContent = labels[g.dataset.code];
				}
			}
		};
		shapeSel.addEventListener("change", update);
		sizeSel.addEventListener("change", update);
		legendSel.addEventListener("change", update);
		update(); // the browser may restore unsaved picks on back/forward or reload
	}

	// Copy buttons
	for (const btn of document.querySelectorAll("[data-copy]")) {
		const label = btn.textContent;
		let reset;
		btn.addEventListener("click", async () => {
			const target = document.getElementById(btn.dataset.copy);
			if (!target) return;
			await navigator.clipboard.writeText(target.textContent.trim());
			btn.textContent = "Copied";
			clearTimeout(reset);
			reset = setTimeout(() => (btn.textContent = label), 1500);
		});
	}

	// Confirm destructive actions
	for (const form of document.querySelectorAll("form[data-confirm]")) {
		form.addEventListener("submit", (e) => { if (!confirm(form.dataset.confirm)) e.preventDefault(); });
	}

	// Tooltips for chart marks: [data-tip] = "title|value|detail"
	const tip = document.createElement("div");
	tip.id = "tip";
	tip.setAttribute("role", "tooltip");
	document.body.append(tip);
	const show = (el, x, y) => {
		const [title, value, detail] = el.dataset.tip.split("|");
		tip.replaceChildren();
		tip.append(title + "  ");
		const b = document.createElement("b");
		b.textContent = value;
		tip.append(b);
		if (detail) tip.append("\n" + detail);
		tip.classList.add("on");
		const r = tip.getBoundingClientRect();
		const left = Math.min(window.innerWidth - r.width - 8, Math.max(8, x - r.width / 2));
		const top = y - r.height - 12 < 8 ? y + 16 : y - r.height - 12;
		tip.style.left = left + "px";
		tip.style.top = top + "px";
	};
	const hide = () => tip.classList.remove("on");
	document.addEventListener("pointerover", (e) => {
		const el = e.target.closest?.("[data-tip]");
		if (el) show(el, e.clientX, e.clientY);
	});
	document.addEventListener("pointermove", (e) => {
		const el = e.target.closest?.("[data-tip]");
		if (el) show(el, e.clientX, e.clientY); else hide();
	});
	document.addEventListener("pointerleave", hide);
	document.addEventListener("focusin", (e) => {
		const el = e.target.closest?.("[data-tip]");
		if (!el) return hide();
		const r = el.getBoundingClientRect();
		show(el, r.left + r.width / 2, r.top);
	});
	document.addEventListener("focusout", hide);
})();
`;

/** Content hash for cache-busting the asset URLs. */
export const ASSET_VERSION = (() => {
	let h = 0x811c9dc5;
	for (const ch of CSS + JS + FAVICON_SVG) h = Math.imul(h ^ ch.charCodeAt(0), 0x01000193);
	return (h >>> 0).toString(36);
})();
