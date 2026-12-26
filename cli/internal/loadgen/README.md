# loadgen - real-mode traffic generator (spec 8.7)

`Run(ctx, plans, Config, t0)` sends the engine's `BuyerPlan`s as an open model: each request leaves at its planned time regardless of server speed, latency is measured from the intended time, and a generator that cannot keep up fails the run instead of dropping requests. `Observer` receives each `engine.LedgerEntry`; the `Result` feeds the run's ledger.

| File | What |
| --- | --- |
| `loadgen.go` | `Config`, `Result`, `Run` |
| `classify.go` | `Classify(status, body, err)` -> outcome and code |

```sh
cd cli && go test -race ./internal/loadgen    # gate_test.go (cannot-keep-up gate), loadgen_test.go
```
