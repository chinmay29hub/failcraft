# model/src/flow

The flow (fluid) engine model of FlashSale, built on `engine/flow`. It trades per-request detail for speed and reports estimated checks with intervals.

- `mod.rs`, `client.rs`, `server.rs`, `race.rs`, `estimates.rs` - assembly, buyers, serving, contention estimates.
- `sql.rs`, `async_sql.rs`, `worker_sql.rs`, `kv.rs`, `queue.rs`, `payment.rs`, `payment_expiry.rs` - stores and async pieces.
- `edge.rs` + `edge/`, `client/` - edge and bot/retry behaviour. `faults.rs`, `k8s.rs` - faults and Kubernetes.

Accuracy versus the exact engine is checked by `make xval`. Tests: `tests/flow*.rs`.
