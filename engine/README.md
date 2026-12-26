# engine/

Rust crates for the deterministic simulation engine, from primitives up to the bindings that ship it.

| Crate                   | Folder      | Role                                                                                |
| ----------------------- | ----------- | ----------------------------------------------------------------------------------- |
| `failcraft-engine-core` | `core/`     | Scheduler, integer time, hashing, RNG streams, distributions, metrics, token frames |
| `failcraft-engine-flow` | `flow/`     | Fast "flow" (fluid) engine primitives                                               |
| `failcraft-registry`    | `registry/` | Table of runnable sims; shared by every binding                                     |
| `failcraft-engine-wasm` | `wasm/`     | wasm-bindgen binding used by the browser worker                                     |
| `failcraft-engine-wasi` | `wasi/`     | WASI binary run by the Go CLI through wazero                                        |

Dependency direction: `core`/`flow` -> (used by) `sims/*` -> `registry` -> `wasm` and `wasi`. All depend on `schema/` for wire types.

## Build and test

- `cargo test --locked --workspace` (all crates; `make test` also builds JS packages).
- `make wasm` then `make engine-assets` for the browser; `make wasi` for the CLI binary.
- `make goldens` regenerates determinism goldens (see `registry/`).

## Rules for this folder

- Determinism is the product: no wall clock, no OS randomness, no `HashMap` iteration order in results, no floating-point in the exact engine's event times (time is integer nanoseconds).
- Any change that alters a golden hash needs an engine version bump first (the workspace version in the root `Cargo.toml`, inherited by every crate).
- wasm and WASI bindings must stay thin; behaviour belongs in `registry` or below.
