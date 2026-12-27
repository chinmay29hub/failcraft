# schema/ (`failcraft-schema`)

Rust definitions of every wire and file contract: the single source of truth. The engine, wasm/WASI bindings, CLI fixtures and web UI all agree through these types.

## Contents

- `src/lib.rs` - exports plus `SCHEMA_VERSION` and `PROTOCOL_VERSION` (worker protocol; mirrored by `packages/engine-client/src/protocol.ts`).
- `src/run.rs` - `RunRequest`, `RunUpdate`, `RunSummary`, `EngineInfo`. `dist.rs` - `Dist`. `seed.rs` - 64-bit seed as 16 hex chars. `toy.rs` - toy sim params.
- `src/flashsale/` - FlashSale design (boxes, links), scenario, edge, Kubernetes, output/summary and real-mode (`real.rs`, not exported to JSON Schema) types.
- `src/design_file.rs`, `src/run_file.rs`, `src/profile.rs` - on-disk design file, run file and calibration profile.
- `src/bin/export_schemas.rs` - writes (or with `--check` verifies) `generated/*.schema.json`, keys sorted so output is byte-stable.
- `generated/` - the exported JSON Schemas (generated; see its README).

## Workflow

1. Edit Rust here.
2. `make schema` regenerates `generated/` and `packages/schema-ts/src/generated.ts`.
3. `make schema-check` (CI) fails if either is stale.

## Used by

Every Rust crate in the workspace, `packages/schema-ts` (via JSON Schema), `sims/flashsale/ui` (validation, form generation), the Go CLI (against the same JSON files).

## Contracts

- Files carry `schema_version` / `version`; changing a field's meaning or removing a field is a breaking change to shared links, saved runs and golden hashes. Add optional fields instead.
- Test: `cargo test --locked -p failcraft-schema`.
