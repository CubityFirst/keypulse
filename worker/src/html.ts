export class Raw {
	constructor(readonly value: string) {}
	toString() {
		return this.value;
	}
}

export const raw = (s: string) => new Raw(s);

export function escape(value: unknown): string {
	const s = String(value);
	// Nearly every value is a number or a plain word. Looking first is far cheaper than five replacements.
	if (!/[&<>"']/.test(s)) return s;
	return s
		.replaceAll("&", "&amp;")
		.replaceAll("<", "&lt;")
		.replaceAll(">", "&gt;")
		.replaceAll('"', "&quot;")
		.replaceAll("'", "&#39;");
}

type Part = Raw | string | number | null | undefined | false | Part[];

function render(v: Part): string {
	if (v === null || v === undefined || v === false) return "";
	if (v instanceof Raw) return v.value;
	if (Array.isArray(v)) return v.map(render).join("");
	return escape(v);
}

/** Tagged template: interpolations are HTML-escaped unless they are `Raw` (or arrays of `Raw`). */
export function html(strings: TemplateStringsArray, ...values: Part[]): Raw {
	let out = strings[0];
	for (let i = 0; i < values.length; i++) out += render(values[i]) + strings[i + 1];
	return new Raw(out);
}

const compactFmt = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const fullFmt = new Intl.NumberFormat("en");

export const compact = (n: number) => (n < 10_000 ? fullFmt.format(n) : compactFmt.format(n));
export const full = (n: number) => fullFmt.format(n);

const roundedFmt = new Intl.NumberFormat("en", { maximumSignificantDigits: 2 });

/** For public pages: like {@link compact}, but never exact, whatever the size. */
export function rounded(n: number): string {
	if (n >= 1000) return compactFmt.format(n);
	return n > 0 && n < 100 ? "under 100" : roundedFmt.format(n);
}

/**
 * Pixel density assumed when turning pointer travel into a real distance. We only know pixels, so
 * this is a typical display today: 24" 1080p is ~92 PPI, 27" 1440p ~109, laptops 140+.
 */
export const AVG_PPI = 110;

/** Pointer travel in pixels as a physical distance on an {@link AVG_PPI} display. */
export function distance(px: number): string {
	const metres = (px / AVG_PPI) * 0.0254;
	if (metres < 1) return `${Math.round(metres * 100)} cm`;
	if (metres < 1000) return `${Math.round(metres)} m`;
	const km = metres / 1000;
	return km < 100 ? `${km.toFixed(1)} km` : `${fullFmt.format(Math.round(km))} km`;
}

export function ago(ms: number | null, now = Date.now()): string {
	if (!ms) return "never";
	const s = Math.max(0, Math.round((now - ms) / 1000));
	if (s < 60) return "just now";
	const m = Math.round(s / 60);
	if (m < 60) return `${m} min ago`;
	const h = Math.round(m / 60);
	if (h < 48) return `${h} h ago`;
	return `${Math.round(h / 24)} days ago`;
}

export const isoDate = (ms: number) => new Date(ms).toISOString().slice(0, 10);
