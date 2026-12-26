# testdata/real

Inputs for real mode (runs against a local stack of real services rather than the simulator).

- `real-run-input.json` - a `RealRunInput`: the request plus what the real stack measured (`duration_ns`, `buckets`, `ledger`, `db`, `payments`); input to `real-summary`.
- `checkout-config.json`, `fakepay-config.json` - config for the Go `checkout` and `fakepay` services in `services/`.

Consumers: `engine/registry`/`engine/wasi` (`real_summary`), `cli/` and `services/` Go tests, `apps/web/e2e/real.spec.ts`. Types: `schema/src/flashsale/real.rs`.
