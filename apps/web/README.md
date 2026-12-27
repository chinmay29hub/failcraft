# apps/web (`@failcraft/web`)

The Failcraft website and in-browser workspace. A Next.js 16 / React 19 app built as a fully static export (`output: "export"`, `trailingSlash: true`) into `out/`. The simulation engine runs in the visitor's browser as a WebAssembly web worker; there is no server.

## Contents

- `app/` - routes (home, scenarios, docs, stories, the workspace at `/sim/flashsale/`, embed, toy and real labs).
- `components/` - React components (`ui/` primitives, `workspace/` editor, charts, docs, embed, real).
- `lib/` - non-React logic: engine access, content loading, workspace state/storage, SEO, charts, experiments, report.
- `content/docs/` - the MDX docs pages. Stories and box pages live in `sims/flashsale/content/` and are wired in by `source.config.ts`.
- `e2e/` - Playwright specs; `test/` - Vitest unit tests; `scripts/` - post-build and Lighthouse scripts.
- `public/` - static files. `public/engine/<version>/` (worker.js + wasm) is generated and git-ignored; `robots.txt` is hand-written.
- Config: `next.config.mjs`, `source.config.ts` (fumadocs collections), `playwright.config.ts` (serves `out/` on :4173; chromium, firefox, webkit), `vitest.config.mts` (jsdom, `test/**/*.test.{ts,tsx}`), `biome.json`.

## Depends on

`@failcraft/engine-client` (worker client), `@failcraft/schema-ts` (types), `@failcraft/sim-flashsale-ui` (sim-specific UI logic), plus `testdata/` and `sims/flashsale/content/` read at build/test time.

## Commands

From the repo root:

- `make setup` once (installs deps and Playwright browsers).
- `make engine-assets` builds the wasm and the worker bundle into `public/engine/` (required before build/e2e).
- `pnpm --filter @failcraft/web dev` - dev server. `pnpm --filter @failcraft/web build` - `next build` then `scripts/csp.mjs`.
- `pnpm --filter @failcraft/web test` (Vitest), `... typecheck`, `... e2e` (needs a build), `make visual`, `make lighthouse`.
- Firefox project fails to launch on some macOS hosts ("Could not find profile folder"); use `-- --project=chromium --project=webkit` there (see `e2e/README.md`).

## Gotchas

- `lib/engine-version.generated.ts`, `public/engine/`, `out/`, `.next/` and `.source/` are generated; never hand-edit or commit them.
- The engine is a prebuilt versioned asset, not bundled by Next. Browser-only engine code must not run during prerender.
- `scripts/csp.mjs` rewrites built HTML to add a hash-based Content-Security-Policy; inline scripts need to survive it (see `e2e/csp.spec.ts`).
- Site URL, nav links and repo URL are defined once in `lib/site.ts`.
