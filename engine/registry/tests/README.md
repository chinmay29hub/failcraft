# engine/registry/tests

- `golden.rs` - replays `testdata/goldens/*.json` and compares hashes; `make goldens` rewrites them (`UPDATE_GOLDENS=1`). Bump the engine version before accepting a changed hash.
- `frames.rs` - token frames are deterministic, time-ordered, name design boxes, and never change results.

Run: `cargo test --locked -p failcraft-registry`.
