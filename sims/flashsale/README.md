# sims/flashsale

Everything specific to the FlashSale simulation (inventory contention when many buyers hit limited stock).

- `model/` - Rust crate `failcraft-sim-flashsale`: the exact and flow models, checks, faults, Kubernetes and edge boxes.
- `ui/` - TypeScript package `@failcraft/sim-flashsale-ui`: catalogue, presets, validation, result parsing, compare, report, profile logic shared by the web app.
- `content/` - MDX: `stories/` (real incidents) and `boxes/` (one reference page per box kind), consumed by `apps/web` via `source.config.ts`.

Fixtures (presets, scenarios, profiles, catalogue) live in `testdata/flashsale/`, not here. Types are in `schema/src/flashsale/`.

Test: `cargo test --locked -p failcraft-sim-flashsale`, `pnpm --filter @failcraft/sim-flashsale-ui test`. Heavy checks: `make perf`, `make xval`.
