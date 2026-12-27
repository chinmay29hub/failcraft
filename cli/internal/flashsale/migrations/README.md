# flashsale/migrations - schema the real services expect

Embedded by `../db.go` (`//go:embed migrations/*.sql`) and applied to the stack's Postgres by `Migrate`. `mysql/` is the MySQL dialect, applied by `MigrateMySQL`.

| File | Creates |
| --- | --- |
| `001_init.sql` | `skus`, `orders`, `idempotency_keys` |
| `002_async.sql` | `orders` columns for async, `orders_pending_expiry` index, `units`, `stock_buckets`, `outbox` (+ indexes) |
| `003_expiry_release.sql` | `orders` columns and the `orders_expired_stock_unrestored` index |
| `mysql/001_init.sql` | MySQL equivalent of 001-003 (only the columns the MySQL store uses; partial unique index emulated by a generated column) |

## Gotchas

- Statements are idempotent (`IF NOT EXISTS`); add `004_...`, never edit an applied file. Keep the MySQL file in step.
- The GRANT block is guarded because CockroachDB cannot GRANT inside a DO block (see `db.go`).
- Stay consistent with `services/internal/{checkout,stock,outbox,expiry}`.
- Exercised by `cd cli && go test -race -tags integration ./internal/flashsale`.
