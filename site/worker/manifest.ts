/** The update manifest each GitHub release publishes as `latest.json`. */
export interface Manifest {
	version: string;
	published_at?: string;
	notes?: string;
	notes_url?: string;
	minimum_system_version?: string;
	macos_arm64?: {
		zip_url?: string;
		zip_sha256?: string;
		zip_size?: number;
		dmg_url?: string;
	};
}

export const MANIFEST_URL = 'https://github.com/hidemikimura/rimble-db-client/releases/latest/download/latest.json';
export const RELEASES_URL = 'https://github.com/hidemikimura/rimble-db-client/releases/latest';
export const APEX_HOST = 'rimble-db-client.io';
/** Seconds the manifest is cached at the edge and by clients. */
export const MANIFEST_MAX_AGE = 300;

/** Parses manifest text; `null` unless it is a JSON object with a non-empty string `version`. */
export function parseManifest(text: string): Manifest | null {
	let value: unknown;
	try {
		value = JSON.parse(text);
	} catch {
		return null;
	}
	if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
	const version = (value as { version?: unknown }).version;
	if (typeof version !== 'string' || version.trim() === '') return null;
	return value as Manifest;
}

/** Where `/download` should send the browser. Only https GitHub URLs are trusted. */
export function downloadTarget(manifest: Manifest | null): string {
	const url = manifest?.macos_arm64?.dmg_url;
	if (typeof url === 'string' && url.startsWith('https://github.com/')) return url;
	return RELEASES_URL;
}

export type Route =
	| { kind: 'redirect-apex'; location: string }
	| { kind: 'update' }
	| { kind: 'download' }
	| { kind: 'asset' };

/** Decides what a request is, from its URL and method alone. */
export function route(url: URL, method: string): Route {
	if (url.hostname === `www.${APEX_HOST}`) {
		const target = new URL(url.toString());
		target.hostname = APEX_HOST;
		return { kind: 'redirect-apex', location: target.toString() };
	}
	const readable = method === 'GET' || method === 'HEAD';
	if (readable && url.pathname === '/api/update') return { kind: 'update' };
	if (readable && (url.pathname === '/download' || url.pathname === '/download/')) return { kind: 'download' };
	return { kind: 'asset' };
}
