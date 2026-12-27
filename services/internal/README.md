# services/internal - service logic

| Package | What |
| --- | --- |
| [`checkout/`](checkout/README.md) | Purchase transactions, stock strategies, stores, admission, payments |
| [`fakepay/`](fakepay/README.md) | Deterministic payment-provider stub |
| [`worker/`](worker/README.md) | Queue worker |
| [`outbox/`](outbox/README.md) | Transactional-outbox relay |
| [`expiry/`](expiry/README.md) | Reservation expiry |
| [`reconciler/`](reconciler/README.md) | Mismatch repair |
| [`stock/`](stock/README.md) | SQL stock compensation shared by services |
| [`vstock/`](vstock/README.md) | Atomic SKU stock on Valkey (Lua) |
| [`mq/`](mq/README.md) | Broker adapters behind one `Bus` |
| [`gate/`](gate/README.md) | Waiting room, lottery, bot filter, signed tickets |
| [`saga/`](saga/README.md) | Temporal order saga (workflow, activities, worker service; binary `cmd/saga`) |
| [`svc/`](svc/README.md) | HTTP, metrics, OpenTelemetry helpers |
| [`dist/`](dist/README.md) | Latency distribution shared with the model |
| [`testinfra/`](testinfra/README.md), [`testpg/`](testpg/README.md), [`testmysql/`](testmysql/README.md) | Throwaway infrastructure for integration tests |

```sh
cd services && go test -race ./...                        # unit
cd services && go test -race -tags integration ./...      # needs Docker (make go-integration)
```
