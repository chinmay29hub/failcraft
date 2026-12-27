# apps/web/scripts

Build and QA scripts for the web app (Node ESM, with `.d.mts` typings for tests). Not the repo-level `scripts/` folder.

- `csp.mjs` - runs after `next build` (`pnpm build`). Parses each HTML file in `out/`, hashes inline scripts and injects a Content-Security-Policy `<meta>` tag (`CSP_BASE` is `default-src 'self'`, no remote hosts). Exports `CSP_BASE` for tests.
- `vercel-output.mjs` - assembles a Vercel Build Output (v3) from `out/`: trailing-slash redirect, security headers (HSTS, nosniff, Permissions-Policy), frame blocking everywhere except `/embed/`, immutable caching for `_next/static` and `engine/`, and `noindex` on previews.
- `lighthouse.mjs` - runs Lighthouse via Playwright's Chromium over the built pages and enforces minimums (performance 0.9, accessibility 0.95, best-practices 0.95, seo 0.9). Use `make lighthouse`, which serves `out/` on :4173 first.

Tests: `../test/csp.test.ts`, `../test/vercel-output.test.ts`.

Gotcha: a new inline script or external origin must pass the CSP; check `e2e/csp.spec.ts`.
