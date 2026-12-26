# sims/toy

`model/` (`failcraft-sim-toy`) - an M/M/1 queue: Poisson arrivals, one server, FIFO; exponential service unless `service_dist` selects another distribution (M/G/1).

It is deliberately small. Its purposes: check the engine's scheduler, RNG and distributions against closed-form queueing results, and provide cheap determinism goldens (`testdata/goldens/toy-*.json`).

- `model/src/lib.rs` - the model and `SIM_ID`/`build`, registered in `engine/registry`.
- `model/tests/analytic.rs` - compares simulated results with theory.

Test: `cargo test --locked -p failcraft-sim-toy`. Params type: `schema/src/toy.rs`. Web lab: `apps/web/app/lab/toy/`.
