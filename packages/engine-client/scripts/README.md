# engine-client/scripts

`build-worker.mjs` - esbuild bundle of `src/worker.ts` plus the wasm binary into `apps/web/public/engine/<engine_version>/` (`worker.js`, `failcraft_engine_wasm_bg.wasm`), and writes `apps/web/lib/engine-version.generated.ts`. Run via `make engine-assets` (after `make wasm`; it fails if `packages/engine-wasm/pkg` is missing). Output is git-ignored.
