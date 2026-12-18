export class Raw {
	constructor(readonly value: string) {}
	toString() {
		return this.value;
	}
}

export const raw = (s: string) => new Raw(s);

export function escape(value: unknown): string {
	return String(value)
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
