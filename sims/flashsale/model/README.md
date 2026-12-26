# sims/flashsale/model (`failcraft-sim-flashsale`)

Rust model of a flash sale: buyers, optional edge (CDN, bot filter, rate limiter, waiting room, lottery), load balancer, checkout replicas, a data store with several stock strategies, async pieces, payments, and optionally Kubernetes behaviour. Two engines: exact (`src/model.rs`, event by event) and flow (`src/flow/`, fluid approximation built on `engine/flow`).

## Layout (`src/`)

- `lib.rs`, `model.rs`, `entities.rs`, `metrics.rs`, `resources.rs` - model core, ids, metric handles, FIFO server pools.
- `stock.rs`, `locks.rs`, `sql/`, `nosql.rs`, `kv.rs`, `replica.rs`, `pooler.rs`, `capabilities.rs` - data stores, row locks, strategies, isolation, group commit.
- `queue/`, `worker.rs`, `outbox.rs`, `reconciler.rs`, `expiry.rs`, `payment.rs`, `fakepay.rs` - async pipeline and payments (`fakepay.rs` mirrors `services/internal/fakepay`).
- `edge/`, `lb.rs`, `traffic.rs` - edge boxes, balancer, bot/identity traits.
- `k8s/` - cluster, pods, HPA/KEDA, probes, rollout, mesh, chaos. `faults.rs` - scenario fault timeline.
- `checks.rs`, `truth.rs` - the correctness checks (e.g. oversold) over a truth ledger.
- `validate.rs`, `values.rs` - design and scenario validation (errors are prefixed `"<box id>: "`).
- `real.rs` - buyer schedule for real mode. `flow/` - the flow-engine model.

## Tests (`tests/`)

Feature tests per area, `presets*.rs` for the 17 presets, `conformance.rs` (replays `testdata/conformance/flashsale*.json`), `perf.rs` and `xval.rs` (both `#[ignore]`; `make perf`, `make xval`). `tests/common/` holds shared helpers; `testdata(path)` reads from the repo `testdata/` folder.

## Contracts

- Deterministic: all randomness through named engine RNG streams; metric ids are formatted only in `metrics.rs`.
- Validation rules are mirrored in `sims/flashsale/ui/src/validate.ts`; keep both in sync (`sims/flashsale/ui/test/validation-vectors.json` pins the engine's exact messages).
