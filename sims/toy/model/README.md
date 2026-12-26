# sims/toy/model (`failcraft-sim-toy`)

Crate for the M/M/1 (or M/G/1) toy simulation. `src/lib.rs` has the model, `SIM_ID` and `build`; `tests/` checks results against queueing theory. Depends on `engine/core` and `schema`; registered in `engine/registry`. Test: `cargo test --locked -p failcraft-sim-toy`. See `../README.md`.
