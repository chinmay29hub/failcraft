# packages/

Shared TypeScript workspace packages (pnpm). All are private.

- `schema-ts/` - types generated from the Rust schema.
- `engine-wasm/` - the wasm-bindgen build output of `engine/wasm`.
- `engine-client/` - worker client and real-mode client over the wasm engine.

Dependency order: `schema-ts` <- `engine-client` -> `engine-wasm`. Used by `apps/web` and `sims/flashsale/ui`. Test all: `pnpm -r test` (after `make engine-assets`).
