# worker - queue worker

Consumes order jobs from the broker (`mq.Bus`) and drives each through the design's pipeline, with replica identity taken from the pod name (`podReplica`). Entry: `New(ctx, cfg, getenv)`, `Handler()` (`/admin/state`, `/admin/start`, `/admin/reset`), `Pending()` (queue depth for gauges).

| File | What |
| --- | --- |
| `worker.go` | `Worker`, `New`, broker connect, HTTP admin handler, pending count |
| `config.go` | `Config` (`FAILCRAFT_CONFIG`): queue, store, stock and payment links; `ParseConfig`, retry/ack policy |
| `job.go` | `execute`: insert the order, charge, confirm, cancel, refund-cancelled, capture |
| `payment.go` | fakepay HTTP client (`paymentClient`), idempotent charge and state transitions |

## Test

```sh
cd services && go test -race ./internal/worker                      # config_test.go, pod_test.go
cd services && go test -race -tags integration ./internal/worker    # worker_integration_test.go, needs Docker
```

Gotchas: ack semantics differ per broker (see `mq`); retry and dead-letter behaviour must match the model.
