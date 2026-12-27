# saga - Temporal order saga

`OrderSaga(Policy)` workflow: `Pay` (retried per `Policy`), then `Confirm`; or `Cancel` when Pay is declined or its retries run out. A final Pay timeout with `reservation_expiry` on, and a provider `pending`, answer `pending` without Confirm or Cancel.

| File | What |
| --- | --- |
| `workflow.go` | `Input`, `Result`, `Policy`, `NewPolicy` (the design's retry onto Temporal's), `OrderSaga` |
| `activities.go` | `Impl` with `Pay`/`Confirm`/`Cancel` backed by injected functions, retry and compensation hooks |
| `service.go` | `Config` (FAILCRAFT_CONFIG), `New` (dial, worker, admin handler), `NewImpl` (activities over HTTP) |
| `start.go` | `Start` a workflow (a repeated ID replays), `NewWorker` |

How it runs (Docker only): the checkout with a `saga` link starts workflow `OrderSaga` after the stock reservation and holds its thread until it ends. The `saga` worker (`cmd/saga`) calls the payment provider through the fault proxy (same `Idempotency-Key` `order-<id>` on every try) and calls the checkout back (`/internal/saga/confirm`, `/internal/saga/cancel`) to settle the order. `StartToCloseTimeout` of Pay is the payment box's `timeout_ms`, capped by the scenario's `payment_window_ms`. The workflow ID is the idempotency key scoped by run and order, because keys repeat across runs.

Metrics (counters, label `box` = the saga box): `retries_total` (Pay attempts after the first), `compensations_total` (orders cancelled). The worker serves them on `/admin/metrics/drain` like the other job services; there is no separate poller.

```sh
cd services && go test -race ./internal/saga    # Temporal test environment, no cluster
make cli-wasm cli-sims services-image && cd cli && go test -tags e2e -run 'TestCatalogueConformanceOnRealInfra/p04-order-saga' ./e2e/   # real Docker
```

Not modelled or exported: worker slot saturation (slots default to the checkout threads), schedule-to-start latency, `task_queue_backlog`. The dev server keeps state in memory.
