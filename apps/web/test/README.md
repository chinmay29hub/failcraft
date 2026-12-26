# apps/web/test

Vitest unit and component tests (jsdom, Testing Library, `fake-indexeddb`). Included by `../vitest.config.mts` as `test/**/*.test.{ts,tsx}`; `setup.ts` loads jest-dom matchers and IndexedDB.

## Run

`pnpm --filter @failcraft/web test` (or `make test`, which runs it with every package).

## Layout

One file per unit, named after the source: `store.test.ts` for `lib/workspace/store.ts`, `canvas.test.tsx` for the canvas, and so on. `fixtures.ts` and `fixtures/profile-calibrated.json` are shared test data.

Cross-cutting tests worth knowing:

- `catalogue-manifest.test.ts` - the UI box catalogue matches `testdata/flashsale/catalogue.json`.
- `content-files.test.ts` - every story and box MDX file satisfies its frontmatter schema.
- `csp.test.ts`, `vercel-output.test.ts` - the `scripts/` post-build tools.

Browser behaviour (routing, a11y, cross-browser determinism) is in `../e2e/`, not here.
