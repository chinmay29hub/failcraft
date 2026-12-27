# sims/flashsale/ui/test

One Vitest file per source module, plus:

- `conformance.test.ts`, `contract.test.ts`, `flow-contract.test.ts` - run presets through the wasm engine (`wasm.ts` loader; needs `make wasm`).
- `validation-vectors.json` - 55 validation cases with the engine's exact messages.
- `fixtures.ts` - shared sample data.

Run: `pnpm --filter @failcraft/sim-flashsale-ui test`.
