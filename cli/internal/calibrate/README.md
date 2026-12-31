# calibrate - measure real costs into a profile (P7)

`failcraft calibrate` measures the running stack (or your own Postgres) and writes a calibration profile that applies to PostgreSQL boxes and sets the design's per-hop network time (`http_hop_ns`).

| File | What |
| --- | --- |
| `calibrate.go` | Measurements: `ConditionalUpdate`, `LockHold`, `FakepayOverhead`, `HTTPHop` (with `LBHops`); `WithStackLock` (advisory lock so two calibrations cannot overlap) |
| `hooks.go` | Postgres hooks: `Statement` and `Commit` latency |
| `build.go` | `Plan(quick, withFakepay, withHTTPHop)` warm-up/run steps and `Build` of the profile from measurements |
| `fit.go` | `FitLogNormal` of a histogram summary |
| `profile.go` | `Parse`, `Validate`, `Ref`, `Save` (atomic, private `profiles/` dir), `List`, `Resolve` |
| `apply.go` | `Apply(design, profile)`: PostgreSQL settings and `http_hop_ns` into a design |

A calibrated `commit_time` is the c=1 COMMIT alone: the model charges the checkout's idempotency claim and finish writes itself (one `stmt_time` plus one `commit_time` each, per request, only with `idempotency: true`), so `conditional_update` measurements feed no profile field.

`http_hop_ns` is the network time the model adds per HTTP hop (client entry + each load balancer, gateway, mesh proxy) to every core answer. Calibrate sends sequential `GET /healthz` through the stack's first load balancer; the checkout answers it without database work. With `hops` = 1 (client entry) + the load balancers from there to the checkout (`LBHops`; 2 for buyers → LB → checkout), each sample is `round trip / hops` and the profile keeps the p50 (n = 1000, 200 with `--quick`). A design whose load balancer does not lead straight to a checkout, or that has a gateway or service mesh, skips it, and the profile has no `http_hop_ns`. A profile without the field (saved before it) means the 1 ms default; `published.json` states that 1 ms.

Profiles land in `$FAILCRAFT_HOME/profiles/` or `--out`; `failcraft run --profile` and the web Calibration tab consume them. (`internal/profile` has a side-effect-free `Apply` and validation with the same signature.)

## Test

```sh
cd cli && go test -race ./internal/calibrate                      # unit; calibrate_realfakepay_test.go also runs here
cd cli && go test -race -tags integration ./internal/calibrate    # calibrate_integration_test.go, hooks_integration_test.go; Docker
make nightly-real                                                 # quick calibration then the real suite
```

Gotchas: measurements use a reserved scratch key and clean up; accuracy is tracked, correctness checks gate.
