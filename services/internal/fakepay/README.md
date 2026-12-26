# fakepay - fake payment provider

Deterministic stub with Stripe-like idempotency keys. `Config` covers `Capture`, `Pending`, `StatusCheck` and `Webhooks` behaviour (provider errors, unknown outcomes, rate limits, pending settlement, delayed capture).

| File | What |
| --- | --- |
| `fakepay.go` | `Config` and its union decoding, HTTP server: `POST/GET /v1/payments`, `GET /v1/payments/{id}`, `.../capture`, `.../refund`, `/admin/snapshot`, `/admin/reset`, `/admin/config` |
| `store.go` | In-memory payment entries and idempotency maps |
| `webhook.go` | Delayed work, `emit`/`deliver` of webhook events (each copy sent once) |

```sh
cd services && go test -race ./internal/fakepay    # fakepay_test.go, async_test.go
```

Gotchas: contracts are `testdata/conformance/fakepay.json` and `fakepay-async.json`; update them first. Admin endpoints are unauthenticated and loopback only.
