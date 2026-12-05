# rimble-db-client.io

Documentation site (Astro + Starlight, Japanese) and the Cloudflare Worker that serves it.

- `src/content/docs/` — pages (Markdown / MDX)
- `src/assets/screenshots/` — screenshots taken with the app's dev-tools driver
- `worker/` — Worker: `/api/update` (latest release manifest for the app's updater, cached 5 min),
  `/download` (302 to the latest DMG), `www` → apex, everything else → static assets

```sh
npm install
npm run dev        # docs only, http://localhost:4321
npm run preview    # build + wrangler dev (Worker and assets together)
npm test           # Worker unit tests
npm run deploy     # build + wrangler deploy (needs `npx wrangler login` once)
```

The manifest is read from the `latest.json` asset of the latest GitHub release
(`hidemikimura/rimble-db-client`), which the release script publishes.
