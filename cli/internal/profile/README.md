# profile - calibration profiles without side effects

Pure functions, no stack or filesystem.

| File | What |
| --- | --- |
| `profile.go` | `ValidID`, `Validate`, `Ref` for an `engine.Profile` |
| `apply.go` | `Apply(design, profile)`: applies the profile's PostgreSQL settings to every PostgreSQL box |

`internal/calibrate` has its own `apply.go`/`profile.go` (file I/O, `Save`, `List`, `Resolve`). A new real box adds a `ComponentProfile` variant with an apply rule and fixture. No tests live in this package; the calibrate tests exercise equivalent code (`cd cli && go test ./internal/profile` compiles only).
