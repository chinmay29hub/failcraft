# checkout - the real-mode checkout service

One checkout replica: `POST /checkout`, `POST /webhooks/payments` (async payments), `GET /product/{sku}`, and `/admin/reset`, `/admin/background`, `/admin/snapshot`, `/admin/metrics/drain` (no auth, loopback only). It mirrors the Rust model's purchase strategies; entry points are `NewServer` (Postgres only) and `NewServerWithEndpoints` (adds Valkey, Memcached, DynamoDB Local, MySQL and queue clients).

## Files

| File | What |
| --- | --- |
| `server.go` | `Server`, handler routes, `StockEndpoints`, wiring of stores |
| `config.go` | `Config` (the `FAILCRAFT_CONFIG` JSON): checkout box, retry/backoff, store/queue/order links; `ReplicaSeed` |
| `strategy.go` | `ParseStrategy` (naive_rmw, select_for_update, conditional_update, lua_reservation, kv_decr, optimistic, group_commit, bucketed, row_per_unit, redis_lock, advisory_lock), isolation parsers |
| `stock.go` | `Stock` interface, `NewStock` / `NewMySQLStock` strategy selection |
| `store.go` | `Store` (Postgres SQL strategies), `Attempt`, `Result` |
| `units.go` | `Units`: row-per-unit stock (one row per unit) |
| `buckets.go` | `Buckets`: bucketed stock probed inside one transaction |
| `groupcommit.go` | `GroupCommit`: one FIFO writer per SKU batching purchases |
| `kv.go` | `StockKV` interface and `KV`: Valkey claim, then order store or queue |
| `memcached_store.go`, `dynamo_store.go` | `MemcachedStock` (decr), `DynamoStock` (DynamoDB Local conditional update) |
| `mysql_store.go` | `MySQLStore`: the four SQL strategies in MySQL's dialect (no RETURNING) |
| `orderdb.go` | Order-database side (Postgres and MySQL): idempotency claims, order status, refunds |
| `idempotency.go` | Idempotency-key claim/finish on `Server` |
| `admission.go` | Checks signed gate tickets (`gate`) |
| `payment.go`, `webhook.go`, `background.go` | fakepay charge/refund with retry, webhook events, delayed capture/status-check goroutines |
| `errors.go` | Maps DB errors to the model's result codes |

## Test

```sh
cd services && go test -race ./internal/checkout                      # unit (admission, config, strategy, mysql, kvstores, product)
cd services && go test -race -tags integration ./internal/checkout    # 8 *_integration_test.go files; need Docker
```

## Gotchas

- Contract: `testdata/conformance/flashsale.json` (update vectors first). Strategy behaviour must match `sims/flashsale/model`.
- DynamoDB endpoints must be private http URLs (enforced in `NewDynamoStock`).
