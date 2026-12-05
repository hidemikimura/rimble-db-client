/**
 * rimble-db-client.io: serves the documentation site (static assets) and
 *   GET /api/update  the latest release manifest, for the app's update check
 *   GET /download    a redirect to the latest DMG
 * and redirects www to the apex domain.
 */
import { MANIFEST_MAX_AGE, MANIFEST_URL, type Manifest, downloadTarget, parseManifest, route } from './manifest';

export interface Env {
	ASSETS: Fetcher;
}

/** Cache key for the manifest (any URL on our own host works for the Cache API). */
const CACHE_KEY = 'https://rimble-db-client.io/__cache/latest.json';

type ManifestResult = { ok: true; manifest: Manifest; body: string } | { ok: false; error: string };

/** The latest manifest, from the edge cache or GitHub. Failures are not cached. */
export async function loadManifest(cache: Cache | undefined, fetcher: typeof fetch = fetch): Promise<ManifestResult> {
	const cached = await cache?.match(CACHE_KEY);
	if (cached) {
		const body = await cached.text();
		const manifest = parseManifest(body);
		if (manifest) return { ok: true, manifest, body };
	}
	let response: Response;
	try {
		response = await fetcher(MANIFEST_URL, { redirect: 'follow', headers: { accept: 'application/json' } });
	} catch (e) {
		return { ok: false, error: `could not reach the release server: ${String(e)}` };
	}
	if (!response.ok) return { ok: false, error: `release server answered ${response.status}` };
	const body = await response.text();
	const manifest = parseManifest(body);
	if (!manifest) return { ok: false, error: 'the release manifest is not valid' };
	await cache?.put(
		CACHE_KEY,
		new Response(body, { headers: { 'content-type': 'application/json', 'cache-control': `public, max-age=${MANIFEST_MAX_AGE}` } }),
	);
	return { ok: true, manifest, body };
}

function json(body: string, status: number, cacheControl: string): Response {
	return new Response(body, {
		status,
		headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': cacheControl },
	});
}

export async function handle(request: Request, env: Env, cache: Cache | undefined, fetcher: typeof fetch = fetch): Promise<Response> {
	const r = route(new URL(request.url), request.method);
	switch (r.kind) {
		case 'redirect-apex':
			return Response.redirect(r.location, 301);
		case 'update': {
			const result = await loadManifest(cache, fetcher);
			if (!result.ok) return json(JSON.stringify({ error: result.error }), 503, 'no-store');
			return json(result.body, 200, `public, max-age=${MANIFEST_MAX_AGE}`);
		}
		case 'download': {
			const result = await loadManifest(cache, fetcher);
			const location = downloadTarget(result.ok ? result.manifest : null);
			return new Response(null, { status: 302, headers: { location, 'cache-control': 'no-store' } });
		}
		case 'asset':
			return env.ASSETS.fetch(request);
	}
}

export default {
	fetch(request: Request, env: Env): Promise<Response> {
		return handle(request, env, caches.default);
	},
} satisfies ExportedHandler<Env>;
