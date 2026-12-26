# services/cmd - service binaries

Each folder is one `main.go`; the Dockerfile builds them all with `go build ./cmd/...` and the image runs one per container. `checkout` and `fakepay` have their own `main` (listen on `$PORT`); the other eight are 8-45 lines that call `svc.Main(name, build)` from `internal/svc`, which also gives them a `<name> health` subcommand.

| Binary | Role |
| --- | --- |
| `checkout` | Checkout replica (purchase strategies, admission, idempotency); `checkout health` is the container healthcheck |
| `fakepay` | Fake payment provider with Stripe-like idempotency, async settlement and webhooks; `fakepay health` |
| `worker` | Queue consumer (`internal/worker`) that processes order jobs and payments |
| `outbox-relay` | Relays the transactional outbox to the broker |
| `reservation-expiry` | Releases expired stock reservations |
| `reconciler` | Repairs payment/order/stock mismatches |
| `saga` | Temporal worker of the order saga (`internal/saga`): Pay with retries, then Confirm or Cancel; `saga health` |
| `waitingroom` | Waiting-room gate (admission tickets) |
| `lottery` | Lottery gate |
| `botfilter` | Bot-filter gate |

```sh
cd services && go build ./cmd/...        # compile all
make services-image                      # the real artefact
```

Gotchas: configuration is `FAILCRAFT_CONFIG` JSON; secrets and addresses are separate env (checkout: `FAILCRAFT_DSN` required, `FAILCRAFT_VALKEY`, `FAILCRAFT_VALKEY_PASSWORD`, `FAILCRAFT_GATE_KEY`, `FAILCRAFT_POD_NAME`; gates: `FAILCRAFT_GATE_KEY` as 32 hex-encoded bytes). Keep `main.go` thin and put logic in `internal/`.
