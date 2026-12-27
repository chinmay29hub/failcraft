# testdata/goldens

Cross-target determinism goldens. Each file has `cases[]`; a case holds a `name`, the `RunRequest`, the `engine_version` it was recorded on, `events_processed`, `result_hash` and `output_hash`.

Files: `toy-*` (M/M/1 and distributions), `flashsale-*` (catalogue, flow, giant, k8s, presets, async stores, edge traffic).

## Consumers

- `engine/registry/tests/golden.rs` - native Rust. Regenerate: `make goldens` (`UPDATE_GOLDENS=1 cargo test -p failcraft-registry --test golden`).
- `packages/engine-wasm/test/determinism.test.ts`, `packages/engine-client/test/client.test.ts` - wasm and worker.
- `apps/web/e2e/determinism.spec.ts` - every browser via `/lab/run/`.

## Rules

- Never hand-edit hashes. If a hash changes, the engine's behaviour changed: bump the engine version first, then regenerate, then review the diff.
- All consumers read every `*.json` here, so new case files are picked up automatically.
