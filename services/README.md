# services/ - real-mode services (Go)

The reference services real mode runs: the first-party half of the "same design on real software" promise. They are compiled into one distroless, non-root image, `failcraft-services:dev`, that the CLI starts under Compose or kind.

Module: `github.com/chinmay29hub/failcraft/services` (Go 1.26, in `go.work` with `cli/`).

## Contents

| Path | What |
| --- | --- |
| `cmd/` | One `main.go` per binary ([README](cmd/README.md)) |
| `internal/` | The logic behind them ([index](internal/README.md)) |
| `Dockerfile` | Multi-stage build: `go build ./cmd/...` into `/out/`, copied to `gcr.io/distroless/static-debian12:nonroot` |

## Build, test, run

```sh
make services-image         # docker build -t failcraft-services:dev services
make go-test                # go test -race ./... (also covers cli/)
make go-lint
make go-integration         # -tags integration: real Postgres/MySQL/brokers in Docker
cd services && go test -race ./internal/checkout
```

Services are not run by hand: `./bin/failcraft up flashsale --design N` starts them with a `FAILCRAFT_CONFIG` JSON built from the design.

## Contracts and gotchas

- Behaviour is pinned by `testdata/conformance/*.json` (checkout, fakepay, async fakepay). Change the vectors first, then the service, then the Rust model.
- Schema changes go in `cli/internal/flashsale/migrations/` (append-only).
- Admin endpoints (`/admin/*`) are unauthenticated by design and bound to loopback by the CLI.
- Services talk only to their sibling containers; they never reach a remote system.
- 19 test files carry `//go:build integration`; plain `go test` skips them.
- The Temporal order saga (`internal/saga`, binary `cmd/saga`) runs on Docker only; the Kubernetes target has no Temporal server. With `slots` in the config (`limited`) the worker also exports `task_queue_backlog` and `activity_slots_busy`.
- A checkout pod started with `FAILCRAFT_BAD_RELEASE=<0..1>` and `FAILCRAFT_RELEASE_BOX=<deployment id>` is the new build of an Argo rollout: it counts `canary_requests_total{box=<deployment>}` and fails that share of requests with 503 and code `bad_release` (`errors_total{code="bad_release"}`). The CLI sets the variable through a pod-template annotation.
