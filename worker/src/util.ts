export function randomToken(bytes = 32): string {
	return base64url(crypto.getRandomValues(new Uint8Array(bytes)));
}

export function base64url(bytes: Uint8Array): string {
	let s = "";
	for (const b of bytes) s += String.fromCharCode(b);
	return btoa(s).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

export async function sha256(value: string): Promise<string> {
	const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));
	return base64url(new Uint8Array(digest));
}

export function isLocalDev(url: URL): boolean {
	return url.protocol === "http:" && (url.hostname === "localhost" || url.hostname === "127.0.0.1");
}

/** `__Host-` cookies need Secure, which plain-http localhost can't always carry. */
export function cookieName(url: URL, base: string): string {
	return isLocalDev(url) ? base : `__Host-${base}`;
}

export function readCookie(request: Request, name: string): string | undefined {
	const header = request.headers.get("Cookie");
	if (!header) return undefined;
	for (const part of header.split(";")) {
		const eq = part.indexOf("=");
		if (eq < 0) continue;
		if (part.slice(0, eq).trim() === name) return decodeURIComponent(part.slice(eq + 1).trim());
	}
	return undefined;
}

export function setCookie(url: URL, name: string, value: string, maxAgeSeconds: number): string {
	const secure = isLocalDev(url) ? "" : "; Secure";
	return `${name}=${encodeURIComponent(value)}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${maxAgeSeconds}${secure}`;
}

export function clearCookie(url: URL, name: string): string {
	return setCookie(url, name, "", 0);
}

export function redirect(location: string, headers: HeadersInit = {}): Response {
	const h = new Headers(headers);
	h.set("Location", location);
	h.set("Cache-Control", "no-store");
	return new Response(null, { status: 303, headers: h });
}

export function json(body: unknown, status = 200): Response {
	return new Response(JSON.stringify(body), {
		status,
		headers: { "Content-Type": "application/json; charset=utf-8", "Cache-Control": "no-store" },
	});
}

/** Same-origin check for state-changing form posts (on top of SameSite=Lax cookies). */
export function isSameOrigin(request: Request, url: URL): boolean {
	const origin = request.headers.get("Origin");
	if (origin) return origin === url.origin;
	const fetchSite = request.headers.get("Sec-Fetch-Site");
	return fetchSite === "same-origin";
}

/**
 * Only allow local, path-only return targets. Browsers drop tabs and newlines from URLs, so a control
 * character is refused too: `/<tab>/evil.example` would otherwise open evil.example.
 */
export function safeReturnTo(value: string | null | undefined): string {
	return value && /^\/(?![/\\])\P{Cc}*$/u.test(value) ? value : "/";
}

/** An absolute https:// URL, or null. Used for picture URLs handed to clients. */
export function httpsOrNull(value: unknown): string | null {
	if (typeof value !== "string" || value.length > 2048) return null;
	try {
		const u = new URL(value);
		return u.protocol === "https:" && !u.username && !u.password ? u.href : null;
	} catch {
		return null;
	}
}
