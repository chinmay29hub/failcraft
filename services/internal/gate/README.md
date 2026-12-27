# gate - edge admission services

A `Gate` (`gate.go`: `Config`, `Decision`, `Visit`, `RunConfig`, `Policy` interface, `New`, `Build(kind)`) runs one `Policy`; it serves `POST /checkout` plus `/admin/start` and `/admin/reset`; each policy issues HMAC-signed, run-scoped tickets that checkout verifies.

| File | What |
| --- | --- |
| `gate.go` | `Gate` HTTP service and the `Policy` interface (`Reset`, `Advance`, `Decide`, `Done`) |
| `waitingroom.go` | `WaitingRoom` policy (queue with expiring tickets) |
| `lottery.go` | `Lottery` policy |
| `botfilter.go` | `BotFilter` policy |
| `ticket.go` | `Ticket`, `Sign`, `Verify`, admission header |

```sh
cd services && go test -race ./internal/gate    # botfilter/gate/lottery/waitingroom tests; no build tag
```

Gotchas: policies are called serially by the Gate. Binaries: `cmd/waitingroom`, `cmd/lottery`, `cmd/botfilter`.
