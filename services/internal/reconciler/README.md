# reconciler - repair mismatches

Periodically repairs stock against `skus.stock_initial` and repairs payments by asking fakepay for the latest payment of an order, then settling (confirm or cancel and refund). Entry: `New`, `Handler()` (start and reset admin endpoints), `Close`; `Pending()` is 0.

| File | What |
| --- | --- |
| `reconciler.go` | `Reconciler`, loop, handler |
| `config.go` | `Config`, store/stock/payment links, policy parsing |
| `repair.go` | `repairStock`, `repairPayments`, `repairPayment`, `settle` |
| `payment.go` | fakepay client: `latest` payment for an order, `refund` |

## Test

```sh
cd services && go test -race -tags integration ./internal/reconciler    # reconciler_integration_test.go (no unit tests)
```

Gotchas: repairs reuse `stock` helpers and must be idempotent.
