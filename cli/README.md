# cli/ - the failcraft CLI (Go)

Real mode: runs a Failcraft design on real software, on local Docker (Compose) or on failcraft's own local kind cluster (`--target k8s`). It embeds the WASI build of the Rust engine (run through wazero), the static web UI and the sim data, and serves the lab UI from a hardened loopback API.

Module: `github.com/chinmay29hub/failcraft/cli` (Go 1.26, part of `go.work` with `services/`).

## Contents

| Path | What |
| --- | --- |
| `cmd/` | Entry points: `failcraft` (the CLI) and three maintainer tools ([README](cmd/README.md)) |
| `internal/` | Every package the CLI is built from ([index](internal/README.md)) |
| `e2e/` | Definition-of-done suite on real containers, build tags `e2e` and `k8s` ([README](e2e/README.md)) |

Subcommands: `up`, `run`, `ui`, `down`, `list`, `export`, `prune`, `doctor`, `calibrate` (see `cmd/failcraft/app.go`).

## Build, test, run (from the repo root)

```sh
make cli                 # cli-assets (WASI engine, presets, static site) then bin/failcraft
make services-image      # failcraft-services:dev, the image real mode runs
./bin/failcraft up flashsale --design 1
make go-test             # go test -race ./... in cli/ and services/
make go-lint             # golangci-lint
make go-integration      # -tags integration, real Postgres/Docker
make e2e-real            # -tags e2e, about 10 minutes
make go-vet-k8s          # compile-checks -tags k8s, runs nothing
make k8s-it              # owner only, creates a real kind cluster
```

## Gotchas and contracts

- `internal/assets/dist/` is build output (git-ignored apart from its README). A plain `go build` or `go test` fails until `make cli-wasm cli-sims` (and `cli-web` for the UI) have filled it; the error names the make target.
- Real mode only ever touches local Docker and failcraft's own `kind-failcraft-*` cluster. Remote clusters are impossible by construction (see `internal/kube`).
- The local API listens on loopback only, uses a per-session token, checks Host and Origin and requires a CSRF header.
- Tests tagged `integration`, `e2e` or `k8s` are excluded from a plain `go test`.
- `cli/pin-images` in this folder is a stray, untracked build artefact of `go build ./cmd/pin-images`; the maintained tool lives in `cmd/pin-images`.
