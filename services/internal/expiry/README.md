# expiry - reservation expiry

Releases stock for reservations that passed their TTL (via `stock`). Entry: `New(ctx, cfg, getenv)`, `Handler()` (start endpoint); `Pending()` always reports 0.

| File | What |
| --- | --- |
| `expiry.go` | `Config`, store and stock links, `Expiry` loop and handler |

## Test

```sh
cd services && go test -race -tags integration ./internal/expiry    # expiry_integration_test.go (no unit tests)
```

Gotchas: schema in `cli/internal/flashsale/migrations/003_expiry_release.sql`; release must be idempotent.
