# sims/flashsale/ui (`@failcraft/sim-flashsale-ui`)

TypeScript logic specific to FlashSale, shared by the web app so components stay thin. Source is exported as-is (`src/index.ts`) and transpiled by Next.

## Contents (`src/`)

- `catalogue.ts`, `capabilities.ts`, `groups.ts`, `roles.ts`, `layout.ts` - box catalogue, which strategies each store supports, box grouping and roles, auto-layout.
- `presets.ts` - the 17 presets and scenarios, imported from `testdata/flashsale/`.
- `schema.ts`, `validate.ts`, `hints.ts` - JSON-Schema-driven form info, client-side design validation (mirrors the Rust validator), setting hints.
- `results.ts`, `metrics.ts`, `format.ts`, `compare.ts`, `sweep.ts`, `report.ts` - result parsing, labels and formatting, run comparison, sweep helpers, report content.
- `profile.ts`, `prediction.ts` - calibration profiles (validated with `schema/generated/profile.schema.json`) and predicted vs measured.

## Test

`pnpm --filter @failcraft/sim-flashsale-ui test` (Vitest, `test/`). Tests include `conformance.test.ts` and `contract.test.ts` against wasm output and `testdata/`, and `validation-vectors.json` (the engine's exact validation messages). Needs `make wasm` for the wasm-backed tests.

## Gotchas

- Data fixtures come from `testdata/`; edit them there.
- Types come from `@failcraft/schema-ts`; never redefine wire types here.
