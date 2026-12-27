# apps/web/e2e

Playwright end-to-end tests run against the static export in `../out/` served on `http://localhost:4173` (`../playwright.config.ts`). Projects: chromium, firefox, webkit.

## Run

`make e2e` (builds engine assets and the site, then runs everything). Or, after a build: `pnpm --filter @failcraft/web e2e`, optionally `-- e2e/seo.spec.ts --project=chromium`.

## Specs (by area)

- Workspace: `workspace`, `shell`, `experiments`, `report`, `real`, `embed`, `scenarios`, `stories`.
- Determinism and engine: `determinism` (every golden in `testdata/goldens/` must hash the same in each browser via `/lab/run/`), `engine-versions`, `budget`.
- Site quality: `nav`, `docs`, `docs-layout`, `site-qa` (responsive widths, 404, empty states), `crawl` (all internal links resolve; sitemap matches), `seo`, `a11y` (axe), `csp`.
- `visual.spec.ts` - screenshot baselines in `visual.spec.ts-snapshots/` (chromium/darwin only).

## Helpers

`helpers.ts` (`naive` deep link, `runAndWait`, `canvasReady`, `notice`) and `content.ts` (reads story and box frontmatter from `sims/flashsale/content/`).

## Gotchas

- Firefox: CI installs every browser (`playwright install --with-deps`) and `make e2e` runs all three projects. On at least one macOS 27/arm64 laptop the bundled Firefox cannot start ("Could not find profile folder", even with a fresh profile and re-install); there run `--project=chromium --project=webkit`. See GUIDE.md section 7.
- Visual tests are skipped unless `FAILCRAFT_VISUAL=1`; use `make visual` to compare and `make visual-update` to rewrite baselines. Review the PNG diffs before committing; the baselines are platform-specific.
- The workspace canvas loads lazily: wait for `.react-flow__node` before interacting.
- Tests need a fresh `make engine-assets` after any Rust change, or they run a stale engine.
