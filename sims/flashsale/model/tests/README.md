# sims/flashsale/model/tests

Integration tests, one file per feature area (strategies, isolation, edge_*, k8s_*, queue, outbox, reconciler, flow*, checks, faults, ...).

- `presets.rs` and friends check the 17 presets in `testdata/flashsale/presets/`.
- `conformance.rs` replays `testdata/conformance/flashsale*.json`.
- `perf.rs` and `xval.rs` are `#[ignore]`d: `make perf`, `make xval`.
- `common/` - shared helpers (`testdata(path)`, request builders, per-area helpers).

Run: `cargo test --locked -p failcraft-sim-flashsale`. Changing a preset or default usually needs goldens regenerated (`make goldens`).
