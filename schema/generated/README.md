# schema/generated

GENERATED JSON Schema files. Do not hand-edit; a manual change is overwritten and CI (`make schema-check`) fails if the files differ from what Rust produces.

Files: `run-request`, `run-update`, `run-summary`, `engine-info`, `toy-params`, `flashsale-params`, `flashsale-summary`, `run-file`, `profile`, `design-file` (each `<name>.schema.json`).

Regenerate: `make schema` (runs `cargo run -p failcraft-schema --bin export-schemas`, then generates `packages/schema-ts/src/generated.ts`). Source of truth: `../src/`.

Consumers: `packages/schema-ts` (TypeScript types), `sims/flashsale/ui` (runtime validation, e.g. `profile.schema.json` and the design form), docs and external tools.
