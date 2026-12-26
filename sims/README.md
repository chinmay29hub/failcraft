# sims/

Simulations that run on the engine. A sim is a Rust model, plus (for FlashSale) UI logic and content.

- `toy/` - M/M/1 queue used to validate the engine against queueing theory and pin goldens.
- `flashsale/` - the main product sim: inventory contention under a flash-sale spike.
  - `model/` Rust model, `ui/` TypeScript helpers for the web app, `content/` MDX stories and box pages.

Adding a sim: implement it as a crate depending on `engine/core` and `schema/`, then register it in the `SIMS` table in `engine/registry/src/lib.rs`. Add goldens in `testdata/goldens/` (`make goldens`).

Run all Rust tests: `cargo test --locked --workspace`.
