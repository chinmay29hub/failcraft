# engine/registry (`failcraft-registry`)

The one list of simulations the engine can run, plus the entry points both bindings call. Target-agnostic.

## `src/lib.rs`

- `SIMS` table: sim id to constructor. Add new sims here only.
- `ENGINE_VERSION` (workspace version), `engine_info()`, `sims()`.
- `create_runner(request_json)` builds a `DynRunner` from a `RunRequest`; `buyer_schedule` and `real_summary` serve real mode (CLI via WASI).

## Tests (`tests/`)

- `golden.rs` - runs every case in `testdata/goldens/*.json` and compares result hashes. Regenerate with `make goldens` (`UPDATE_GOLDENS=1`).
- `frames.rs` - token frames are deterministic, time-ordered, name design boxes, and never change results.

## Used by

`engine/wasm`, `engine/wasi`. Depends on `engine/core`, `schema`, `sims/toy/model`, `sims/flashsale/model`.

## Contract

If a golden hash changes, bump the engine version first; the changed hash is the evidence that old shared links and runs no longer reproduce.
