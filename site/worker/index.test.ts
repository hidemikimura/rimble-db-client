import { describe, expect, it, vi } from 'vitest';
import { handle, loadManifest } from './index';
import { MANIFEST_URL, RELEASES_URL, downloadTarget, parseManifest, route } from './manifest';

const MANIFEST = {
	version: '0.1.0',
	macos_arm64: {
		zip_url: 'https://github.com/hidemikimura/rimble-db-client/releases/download/v0.1.0/Rimble-DB-Client-0.1.0-macos-arm64.zip',
		zip_sha256: 'ab'.repeat(32),
		zip_size: 123,
		dmg_url: 'https://github.com/hidemikimura/rimble-db-client/releases/download/v0.1.0/Rimble-DB-Client-0.1.0.dmg',
	},
};

/** An in-memory stand-in for the Workers Cache API. */
function memoryCache(): Cache {
	const store = new Map<string, Response>();
	return {
		match: async (key: RequestInfo | URL) => store.get(String(key))?.clone(),
		put: async (key: RequestInfo | URL, response: Response) => {
			store.set(String(key), response.clone());
		},
	} as unknown as Cache;
}

const assets = { fetch: vi.fn(async () => new Response('asset')) } as unknown as Fetcher;
const env = { ASSETS: assets };
const okFetch = (body: unknown) => vi.fn(async () => new Response(JSON.stringify(body), { status: 200 })) as unknown as typeof fetch;

describe('parseManifest', () => {
	it('accepts an object with a version', () => {
		expect(parseManifest(JSON.stringify(MANIFEST))?.version).toBe('0.1.0');
	});
	it.each(['', 'not json', '[]', 'null', '{"version": 1}', '{"version": "  "}', '{}'])('rejects %j', (text) => {
		expect(parseManifest(text)).toBeNull();
	});
});

describe('downloadTarget', () => {
	it('uses the DMG of the manifest', () => {
		expect(downloadTarget(MANIFEST)).toBe(MANIFEST.macos_arm64.dmg_url);
	});
	it('falls back to the releases page without a trusted URL', () => {
		expect(downloadTarget(null)).toBe(RELEASES_URL);
		expect(downloadTarget({ version: '1', macos_arm64: { dmg_url: 'https://evil.example/x.dmg' } })).toBe(RELEASES_URL);
	});
});

describe('route', () => {
	const at = (u: string, m = 'GET') => route(new URL(u), m);
	it('redirects www to the apex keeping the path', () => {
		expect(at('https://www.rimble-db-client.io/guides/tables/?q=1')).toEqual({
			kind: 'redirect-apex',
			location: 'https://rimble-db-client.io/guides/tables/?q=1',
		});
	});
	it('recognises the API and download paths', () => {
		expect(at('https://rimble-db-client.io/api/update').kind).toBe('update');
		expect(at('https://rimble-db-client.io/download').kind).toBe('download');
		expect(at('https://rimble-db-client.io/download/').kind).toBe('download');
		expect(at('https://rimble-db-client.io/api/update', 'POST').kind).toBe('asset');
		expect(at('https://rimble-db-client.io/guides/').kind).toBe('asset');
	});
});

describe('handle', () => {
	it('serves the manifest as JSON and caches it', async () => {
		const cache = memoryCache();
		const fetcher = okFetch(MANIFEST);
		const res = await handle(new Request('https://rimble-db-client.io/api/update'), env, cache, fetcher);
		expect(res.status).toBe(200);
		expect(res.headers.get('content-type')).toBe('application/json; charset=utf-8');
		expect(res.headers.get('cache-control')).toBe('public, max-age=300');
		expect(await res.json()).toEqual(MANIFEST);
		expect(fetcher).toHaveBeenCalledWith(MANIFEST_URL, expect.objectContaining({ redirect: 'follow' }));

		await handle(new Request('https://rimble-db-client.io/api/update'), env, cache, fetcher);
		expect(fetcher).toHaveBeenCalledTimes(1);
	});

	it('answers 503 and caches nothing when GitHub fails', async () => {
		const cache = memoryCache();
		const failing = vi.fn(async () => new Response('nope', { status: 404 })) as unknown as typeof fetch;
		const res = await handle(new Request('https://rimble-db-client.io/api/update'), env, cache, failing);
		expect(res.status).toBe(503);
		expect(res.headers.get('cache-control')).toBe('no-store');
		expect(((await res.json()) as { error: string }).error).toContain('404');
		expect((await loadManifest(cache, okFetch(MANIFEST))).ok).toBe(true);
	});

	it('rejects an invalid manifest', async () => {
		const res = await handle(new Request('https://rimble-db-client.io/api/update'), env, memoryCache(), okFetch({ nope: 1 }));
		expect(res.status).toBe(503);
	});

	it('redirects /download to the DMG, or to the releases page on failure', async () => {
		const ok = await handle(new Request('https://rimble-db-client.io/download'), env, memoryCache(), okFetch(MANIFEST));
		expect(ok.status).toBe(302);
		expect(ok.headers.get('location')).toBe(MANIFEST.macos_arm64.dmg_url);
		const throwing = vi.fn(async () => {
			throw new Error('offline');
		}) as unknown as typeof fetch;
		const fallback = await handle(new Request('https://rimble-db-client.io/download'), env, memoryCache(), throwing);
		expect(fallback.headers.get('location')).toBe(RELEASES_URL);
	});

	it('passes everything else to the static assets', async () => {
		const res = await handle(new Request('https://rimble-db-client.io/guides/tables/'), env, memoryCache());
		expect(await res.text()).toBe('asset');
	});
});
