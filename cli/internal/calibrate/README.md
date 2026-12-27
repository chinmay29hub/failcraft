# calibrate - measure real costs into a profile (P7)

`failcraft calibrate` measures the running stack (or your own Postgres) and writes a calibration profile that applies to PostgreSQL boxes.

| File | What |
| --- | --- |
| `calibrate.go` | Measurements: `ConditionalUpdate`, `LockHold`, `FakepayOverhead`; `WithStackLock` (advisory lock so two calibrations cannot overlap) |
| `hooks.go` | Postgres hooks: `Statement` and `Commit` latency |
| `build.go` | `Plan(quick, withFakepay)` warm-up/run steps and `Build` of the profile from measurements |
| `fit.go` | `FitLogNormal` of a histogram summary |
| `profile.go` | `Parse`, `Validate`, `Ref`, `Save` (atomic, private `profiles/` dir), `List`, `Resolve` |
| `apply.go` | `Apply(design, profile)`: PostgreSQL settings into a design |

Profiles land in `$FAILCRAFT_HOME/profiles/` or `--out`; `failcraft run --profile` and the web Calibration tab consume them. (`internal/profile` has a side-effect-free `Apply` and validation with the same signature.)

## Test

```sh
cd cli && go test -race ./internal/calibrate                      # unit; calibrate_realfakepay_test.go also runs here
cd cli && go test -race -tags integration ./internal/calibrate    # calibrate_integration_test.go, hooks_integration_test.go; Docker
make nightly-real                                                 # quick calibration then the real suite
```

Gotchas: measurements use a reserved scratch key and clean up; accuracy is tracked, correctness checks gate.
