# outbox - transactional outbox relay

Reads unsent rows from the outbox table (written in the order transaction) and publishes them to the broker through `mq.Bus` with retries and jitter. Entry: `New`, `Handler()` (`/admin/state`, `/admin/start`, `/admin/reset`), `Pending`, `Close`; the polling interval comes from `parsePolling`.

| File | What |
| --- | --- |
| `relay.go` | `Relay`, poll/publish loop, HTTP handler, seeded jitter |
| `config.go` | `Config`, store and queue links, `ParseConfig` |

## Test

```sh
cd services && go test -race ./internal/outbox                      # config_test.go
cd services && go test -race -tags integration ./internal/outbox    # relay_integration_test.go
```

Gotchas: delivery is at-least-once, so consumers must be idempotent. Table shape: `cli/internal/flashsale/migrations/002_async.sql`.
