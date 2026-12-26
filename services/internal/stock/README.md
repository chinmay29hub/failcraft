# stock - SQL stock compensation

Shared by checkout, worker, expiry and reconciler.

| File | Exported |
| --- | --- |
| `restore.go` | `RestoreTx(ctx, tx, strategyKind, order)`: put an order's stock back inside a transaction, per strategy |
| `compensation.go` | `RestoreCancelledKV`: restore KV-held stock for cancelled orders |
| `expiry.go` | `StampExpiry`: stamp reservation expiry on orders |

```sh
cd services && go test -race -tags integration ./internal/stock    # restore_integration_test.go
```

Gotcha: restores must be idempotent so a retry cannot oversell.
