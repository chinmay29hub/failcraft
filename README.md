# Failcraft

Failcraft is an open-source simulation platform for exploring how systems fail. A deterministic Rust engine (compiled to WASM) runs simulations in the browser, a static Next.js site presents them, and a Go CLI runs the same designs on real containers (Docker, or failcraft's own local kind cluster).

The first simulation is **Flash Sale**: many buyers, limited stock, and a design you can change (stores, queues, payments, edge, Kubernetes) to see what breaks.

## Prerequisites

- **Rust** via [rustup](https://rustup.rs). `rust-toolchain.toml` pins 1.99.1 with the `wasm32-unknown-unknown` and `wasm32-wasip1` targets, rustfmt and clippy.
- **wasm-bindgen-cli** at exactly the `wasm-bindgen` version in `Cargo.lock` (`make setup` installs it).
- **Node** 22.12 or newer (`.nvmrc` pins the recommended version) and **pnpm** 11.22.0.
- **Playwright browsers** (`make setup` installs them) for `make e2e`.
- **Go** 1.26 and golangci-lint v2 for `cli/` and `services/`.
- **Docker** with Compose 2.23.1 or newer, only for real mode. 8 GB of memory for Docker is recommended.

## Quickstart

```sh
make setup                                    # wasm targets, wasm-bindgen-cli, golangci-lint, pnpm install, Playwright
make engine-assets                            # build the wasm engine and worker the site loads
pnpm --filter @failcraft/web dev              # web app at http://127.0.0.1:3000
```

Real mode (needs Docker):

```sh
make cli services-image                       # bin/failcraft and the failcraft-services:dev image
./bin/failcraft doctor flashsale              # can this machine run it?
./bin/failcraft up flashsale --design 1       # start the stack and open the lab UI
./bin/failcraft down                          # stop it (down --purge also removes data)
```

`--target k8s` runs the same design on failcraft's own local kind cluster instead of Compose.

## Architecture

```mermaid
flowchart LR
  S[schema/ Rust types] --> E[engine/ + sims/ Rust]
  E -->|wasm-bindgen| W[packages/engine-wasm + engine-client]
  W --> A[apps/web Next.js static site]
  E -->|WASI + wazero| C[cli/ failcraft]
  C -->|Compose or kind| R[services/ real containers]
  C -->|local API + embedded UI| A
  T[testdata/ goldens, conformance] -.-> E
  T -.-> R
```

The same design JSON runs in the model (exact or flow engine) and on real software; the engine judges both with the same checks, and golden hashes keep native, wasm and browser results identical.

## Repository layout

| Folder                                            | What                                                                  |
| ------------------------------------------------- | --------------------------------------------------------------------- |
| [`schema/`](schema/README.md)                     | Wire and file contracts (Rust source of truth, generated JSON Schema) |
| [`engine/`](engine/README.md)                     | Deterministic engine: core, flow, registry, wasm and WASI builds      |
| [`sims/`](sims/README.md)                         | Simulations (toy queue, Flash Sale model, UI logic, content)          |
| [`packages/`](packages)                           | `schema-ts`, `engine-wasm`, `engine-client` (TypeScript)              |
| [`apps/web/`](apps/web/README.md)                 | Next.js static site, workspace UI, docs, Playwright e2e               |
| [`cli/`](cli/README.md)                           | The `failcraft` CLI (Go): real mode, local API, calibration           |
| [`services/`](services/README.md)                 | Real-mode services (Go) built into `failcraft-services:dev`           |
| [`testdata/`](testdata/README.md)                 | Goldens, conformance vectors, presets, xval spec                      |
| [`scripts/`](scripts/README.md)                   | Node scripts (engine archive, installer tests)                        |
| [`docs/`](docs/README.md)                         | Research, mockups, phase plans with status                            |
| [`.github/`](.github/README.md)                   | CI, deploy and nightly workflows                                      |
| [`simulation_ideas/`](simulation_ideas/README.md) | Concept notes for candidate simulations                               |

Root files: `DESIGN.md` (UI design system), `2026-11-29-failcraft-design.md` (design spec), `CONTRIBUTING.md`, `install.sh` (CLI installer).

## Testing matrix

| Target                          | Covers                                                                      |
| ------------------------------- | --------------------------------------------------------------------------- |
| `make test`                     | Rust workspace tests, engine assets, JS tests                               |
| `make xval`                     | Flow vs exact engine cross-validation                                       |
| `make e2e`                      | Playwright on Chromium, Firefox, WebKit against the static build            |
| `make visual`                   | Chromium screenshot baselines (per platform, not in CI)                     |
| `make go-test` / `make go-lint` | Go unit tests with `-race`, golangci-lint                                   |
| `make go-integration`           | Go tests with `-tags integration` on real Postgres, MySQL, brokers (Docker) |
| `make e2e-real`                 | Real-mode definition-of-done suite (Docker, about 10 min)                   |
| `make nightly-real`             | Calibration plus real suite plus accuracy report                            |
| `make go-vet-k8s`               | Compile check of the `k8s` build tag                                        |
| `make k8s-it`                   | Owner only: live kind cluster suite                                         |
| `make scripts-test`             | `node --test scripts/*.test.mjs`                                            |
| `make ci`                       | What CI runs on pull requests                                               |

## Real-mode catalogue

Which technologies run on real software (Docker, Kubernetes, opt-in) and which stay model-only: [`apps/web/content/docs/real-catalogue.mdx`](apps/web/content/docs/real-catalogue.mdx). Build status per phase: [`docs/superpowers/plans/README.md`](docs/superpowers/plans/README.md).

## Safety

- Real mode runs only on your local Docker or on failcraft's own `kind-failcraft-*` cluster. It never uses a remote or ambient cluster: no `--kube-context`, no `~/.kube`, no bring-your-own kubeconfig; this is enforced in code and tested.
- The local API listens on loopback only with a session token, Host/Origin checks and CSRF protection. Stack admin endpoints are unauthenticated and bound to random loopback ports.
- With `--postgres <dsn>` failcraft uses only the `failcraft_flashsale` schema on that instance.

See [CONTRIBUTING.md](CONTRIBUTING.md) for every command and the engine rules.

## Licence

Apache-2.0, see [LICENSE](LICENSE). Dependencies must be OSI-licensed.
