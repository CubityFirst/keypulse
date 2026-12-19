// GET /download: sends the browser straight to the installer on the latest GitHub release.
//
// The release workflow keeps GitHub's "latest" on a release whose build has finished (see
// .github/workflows/release.yml), so its assets are there by the time it's latest. If the
// lookup fails, or the latest release has no Windows exe, this falls back to the release page.

const REPO = "CubityFirst/keypulse";
export const RELEASES_PAGE = `https://github.com/${REPO}/releases/latest`;
const LATEST_API = `https://api.github.com/repos/${REPO}/releases/latest`;
const INSTALLER = /^keypulse-v[\w.+-]+-windows-x64\.exe$/;
const DOWNLOAD_PREFIX = `https://github.com/${REPO}/releases/download/`;

/** The Windows exe's download URL from a GitHub release, or null if it has none. */
export function installerUrl(release: unknown): string | null {
	const assets = (release as { assets?: unknown } | null)?.assets;
	if (!Array.isArray(assets)) return null;
	for (const asset of assets) {
		const { name, browser_download_url: url } = (asset ?? {}) as Record<string, unknown>;
		if (
			typeof name === "string" &&
			INSTALLER.test(name) &&
			typeof url === "string" &&
			url.startsWith(DOWNLOAD_PREFIX)
		)
			return url;
	}
	return null;
}

export async function handleDownload(): Promise<Response> {
	let target = RELEASES_PAGE;
	try {
		const res = await fetch(LATEST_API, {
			headers: {
				Accept: "application/vnd.github+json",
				"User-Agent": "keypulse-site",
				"X-GitHub-Api-Version": "2022-11-28",
			},
			// Unauthenticated API calls are rate-limited per IP, so each colo asks at most every 5 minutes.
			cf: { cacheEverything: true, cacheTtl: 300 },
		});
		if (res.ok) target = installerUrl(await res.json()) ?? RELEASES_PAGE;
		else console.error("latest release lookup failed", res.status);
	} catch (err) {
		console.error("latest release lookup failed", err instanceof Error ? err.message : err);
	}
	return new Response(null, {
		status: 302,
		headers: { Location: target, "Cache-Control": "public, max-age=300" },
	});
}
