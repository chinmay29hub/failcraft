# engine/core (`failcraft-engine-core`)

The deterministic, single-threaded exact engine that every simulation model plugs into.

## Files (`src/`)

- `engine.rs` - event scheduler, the `Model` trait and `Engine`.
- `time.rs` - integer-nanosecond time types. `hash.rs` - FNV-1a and splitmix64. `rng.rs` - named RNG streams (xoshiro256++) derived from the seed and a string key, so adding a stream never shifts others.
- `dist.rs` - samplers for the schema's `Dist` kinds. `metrics.rs` - bucketed counters, gauges and histograms with Prometheus-style ids.
- `runner.rs` - `DynRunner`: type-erased stepping (`step_updates`, `is_done`, `take_frames`) used by the bindings.
- `tokens.rs` - sampled request tokens for the canvas; frames format `FCT1` (mirrored by `packages/engine-client/src/frames.ts`). Recording is a side channel and never changes results.

## Used by

`sims/toy/model`, `sims/flashsale/model`, `engine/registry`, `engine/wasm`.

## Test

`cargo test --locked -p failcraft-engine-core`. Cross-target determinism is checked by `engine/registry/tests/golden.rs`.

## Contracts

- Same seed and request produce identical output on every platform. Do not introduce iteration over unordered collections or platform-dependent math in event timing.
- The frames header and field layout are frozen; change them only with a version bump on both the Rust and TS sides.
