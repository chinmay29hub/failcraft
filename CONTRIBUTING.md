# Contributing to Failcraft

Failcraft is licensed under Apache-2.0. Contributions are accepted under the same licence, and dependencies must be OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0).

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately, as described in [SECURITY.md](SECURITY.md), not as public issues.

## Ways to help

- **Report a bug** with the [bug template](https://github.com/chinmay29hub/failcraft/issues/new/choose). For a simulation, include the preset, the engine (Exact or Flow) and the seed.
- **Suggest a scenario or a box.** A public post-mortem of a real incident is the best starting point.
- **Improve the docs.** The docs live in `apps/web/content/docs/` and the box pages cite their sources from `research/`.
- **Fix something.** Open an issue first for anything larger than a small fix, so we agree on the approach before you spend the time.

A pull request should pass the checks for its [setup tier](#setup-tiers) below (`make ci` only where the tier requires it), include a test for new behaviour, and follow the [commit message](#commit-messages) rules. The pull request template lists the rest.

## Setup tiers

You do not need the full toolchain for every change:

- **Docs and stories only** (this file, `apps/web/content/docs/`, `sims/flashsale/content/stories/`): Node 22.12 or newer and pnpm 11.22.0, then `pnpm install`. Run `pnpm lint` before opening a pull request.
- **Web UI or engine**: add Rust and Go 1.26 (below; `make setup` installs golangci-lint with Go) and run `make setup`, then `make test`, `pnpm lint`, `cargo fmt --check` and `cargo clippy --locked --workspace --all-targets -- -D warnings`.
- **CLI, real mode or Kubernetes**: add Docker (below), then run `make ci`.

## Prerequisites

- Rust via [rustup](https://rustup.rs). `rust-toolchain.toml` pins 1.99.1, rustfmt, clippy and the `wasm32-unknown-unknown` and `wasm32-wasip1` targets.
- `wasm-bindgen-cli` at exactly the `wasm-bindgen` version in `Cargo.lock` (`make setup` installs it).
- Playwright browsers (`make setup` installs them) for `make e2e`.
- Node 22.12 or newer. Node 26 is recommended: run `nvm use` (or your version manager's equivalent) to pick up `.nvmrc`.
- pnpm 11.22.0 (pinned by `packageManager` in `package.json`). Corepack is not bundled with Node 25 and newer, so install pnpm with `npm i -g pnpm@11.22.0` or the [standalone installer](https://pnpm.io/installation).
- Go 1.26, for the CLI (`cli/`) and the real-mode services (`services/`).
- Docker with Compose 2.23.1 or newer, for real mode; 8 GB of memory for Docker is recommended. Docker Desktop's licence may not cover corporate use; free runtimes work too: [Colima](https://github.com/abiosoft/colima), [Rancher Desktop](https://rancherdesktop.io) (dockerd/moby engine), or Docker Engine on Linux.
- golangci-lint v2 (`make setup` installs the pinned version).

## Commands

| Command               | Does                                                                                                                                                                                                                           |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `make setup`          | Adds the wasm targets, installs `wasm-bindgen-cli` at the `Cargo.lock` version and golangci-lint, runs `pnpm install`, installs Playwright browsers                                                                            |
| `make test`           | Rust tests, builds the wasm engine and worker, then JS tests                                                                                                                                                                   |
| `make e2e`            | Builds the static site and runs Playwright on Chromium, Firefox and WebKit                                                                                                                                                     |
| `make lighthouse`     | Audits the current static export with desktop Lighthouse and writes JSON reports to `tmp/lighthouse/`                                                                                                                          |
| `make visual`         | Builds the site and compares the workspace screenshot with the committed baseline (Chromium only; baselines are per platform, so it is not part of `make ci`)                                                                  |
| `make visual-update`  | Same, but rewrites the baseline in `apps/web/e2e/visual.spec.ts-snapshots/`. Review the new PNG before committing                                                                                                              |
| `make goldens`        | Regenerates every golden file (`UPDATE_GOLDENS=1`). Review the diff: a changed golden means changed engine behaviour (see below)                                                                                               |
| `make schema`         | Regenerates JSON Schemas and TypeScript types from the Rust types                                                                                                                                                              |
| `make perf`           | Flash-sale performance smoke (release build, `#[ignore]`d test): the default scenario must run in under 1 s. Not part of `make ci`                                                                                             |
| `make cli-assets`     | Builds what the CLI embeds: the WASI engine, the flash-sale presets and scenarios, and the static site                                                                                                                         |
| `make services-image` | Builds the `failcraft-services:dev` image (checkout and fakepay) that real mode runs                                                                                                                                           |
| `make cli`            | Builds `cli-assets`, then `bin/failcraft`. Calls pnpm, so run it with Node 26 on `PATH`                                                                                                                                        |
| `make go-test`        | Go unit tests with `-race` in `cli/` and `services/` (builds the WASI engine first)                                                                                                                                            |
| `make go-lint`        | golangci-lint in `cli/` and `services/`                                                                                                                                                                                        |
| `make go-integration` | Go integration tests (`-tags integration`) against real Postgres and Docker; builds `services-image` first                                                                                                                     |
| `make e2e-real`       | Builds `cli` and `services-image`, then runs the definition-of-done suite in `cli/e2e/` on real containers (about 10 minutes). `FAILCRAFT_MEASURE=1` also writes each container kind's peak RAM to `cli/e2e/measured-ram.json` |
| `make nightly-real`   | Calibrates an isolated local stack and runs the real-mode suite with that profile. Writes the accuracy report and history to `tmp/nightly/` by default                                                                         |
| `make go-vet-k8s`     | Compile-checks the `//go:build k8s` code with `go vet -tags k8s`. Runs no test and never touches a cluster                                                                                                                     |
| `make k8s-it`         | Owner only: runs the live Kubernetes suite on a real kind cluster (see Kubernetes target). Refuses when run by automation; not part of `make ci`                                                                               |
| `make xval`           | Flow vs exact engine cross-validation (also in `make ci`)                                                                                                                                                                      |
| `make scripts-test`   | `node --test scripts/*.test.mjs`                                                                                                                                                                                               |
| `make ci`             | Everything CI runs: fmt, clippy, schema-check, tests, typechecks, lint, e2e, go-lint, go-test                                                                                                                                  |

Before opening a pull request, run the checks for your setup tier above; run `make ci` only for the CLI, real mode or Kubernetes tier. `make e2e` checks the initial JavaScript for every exported public page against a 320 KiB gzip budget. The browser engine has a separate 1.5 MiB gzip budget.

The production deployment uses `@vercel/analytics` under the MIT license. Local and preview builds omit the analytics client.

## Repo map

Every meaningful folder has its own `README.md` (purpose, contents, build/test commands, gotchas): start at [`cli/`](cli/README.md), [`services/`](services/README.md), [`research/`](research/README.md), [`scripts/`](scripts/README.md), [`.github/`](.github/WORKFLOWS.md) and the root [README](README.md). The real-mode catalogue status is in `apps/web/content/docs/real-catalogue.mdx`.

```
Cargo.toml  Makefile  rust-toolchain.toml     # Rust workspace and task runner
package.json  pnpm-workspace.yaml  turbo.json  biome.json
.github/workflows/               # ci.yml, real-infra.yml, k8s.yml, release.yml, codeql.yml (see .github/WORKFLOWS.md)
scripts/  docs/  install.sh
testdata/goldens/                  # golden hashes shared by native, wasm and browser tests (one file per suite, incl. flashsale-stores-async.json and flashsale-k8s.json)
testdata/flashsale/                # flash-sale presets, scenarios and box-defaults.json
testdata/conformance/              # conformance vectors shared by the sims and the real-mode services (P6a real-infra suite reads only conformance/flashsale.json)
schema/                            # failcraft-schema: wire and file contracts; generated/*.schema.json
engine/core/                       # failcraft-engine-core: time, RNG, hashing, event engine, runner
engine/registry/                   # failcraft-registry: the sim table and engine version, shared by every binding
engine/wasm/                       # failcraft-engine-wasm: wasm-bindgen bindings
engine/wasi/                       # failcraft-engine-wasi: the WASI build of the engine the CLI runs through wazero
sims/toy/model/                    # failcraft-sim-toy: the toy queue simulation
sims/flashsale/model/              # failcraft-sim-flashsale: model (sql/, edge/, kv, pooler, queue/, k8s/, nosql, replica, outbox, reconciler, expiry, worker, payment, fakepay, faults.rs), checks, metrics, tests
sims/flashsale/ui/                 # @failcraft/sim-flashsale-ui: workspace logic for FlashSale (validation, presets, results selectors)
packages/schema-ts/                # @failcraft/schema-ts: TypeScript types generated from the schemas
packages/engine-wasm/              # @failcraft/engine-wasm: wasm build output (pkg/ is generated) and tests
packages/engine-client/            # @failcraft/engine-client: worker protocol and client
apps/web/                          # @failcraft/web: Next.js static export, Playwright e2e
apps/web/content/docs/             # site docs (MDX)
sims/flashsale/content/            # stories and box reference pages (see the READMEs there)
cli/                               # the failcraft CLI (Go): up/run/down on Docker, local API, traffic generator; e2e/ is the real-mode suite
services/                          # real-mode services (Go): checkout and fakepay, built into failcraft-services:dev
```

`make test` and the site build both reject content that breaks the frontmatter or section contract, naming the file.

**Conformance vectors:** a change to fakepay's or checkout's behaviour updates `testdata/conformance/*.json` first. The vectors are the contract the services, the model and the real-mode suite share (P6a's real-infra suite reads `conformance/flashsale.json` only).

## Real mode

`./bin/failcraft up flashsale --design 1` starts a design's containers on Docker and opens the lab UI; `make e2e-real` checks that every preset's key effect reproduces on real containers. To work on the lab UI against a running stack, run the site's dev server and point the CLI at it:

```sh
PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web dev   # http://127.0.0.1:3000
./bin/failcraft ui --dev-ui http://127.0.0.1:3000
```

The stack's own admin endpoints (checkout and fakepay `/admin/*`, the Toxiproxy API, Grafana with `--observability`) have no authentication: they listen only on random `127.0.0.1` ports, and anything that reaches them can only reset or break the sim's own containers.

Rust types in `schema/` are the source of truth for the wire format. After changing them run `make schema`; `make schema-check` (part of CI) fails if generated files are stale.

### Calibration and the nightly job

`failcraft calibrate` measures the Flash Sale stack already running on Docker or on your own Postgres. It measures Postgres statement and commit latency, conditional-update latency across concurrencies, lock-hold time and FakePay overhead. Profiles are saved under `$FAILCRAFT_HOME/profiles/`. Use `--out profile.json` to export one for the workspace Calibration tab and `failcraft run --profile profile.json`.

Model accuracy is `1 − |predicted − measured| / max(|predicted|, |measured|)`, clamped to [0, 1]. The report omits metrics with two zero values. Correctness checks decide whether the nightly job passes. It records accuracy for each completed run, including runs with failing correctness checks.

Run `PATH=/opt/homebrew/bin:$PATH make nightly-real` with Docker or OrbStack to reproduce the nightly real-mode run. It calibrates on the dedicated `failcraft-nightly` project, then passes that profile to the existing real-mode suite. Read `tmp/nightly/summary.md` for the current report and `tmp/nightly/accuracy-history.jsonl` for previous values. Set `NIGHTLY_DIR` to an absolute path to choose another output directory.

Each later phase that adds a real box supplies a `ComponentProfile` variant, a calibration hook with an advisory lock, a reserved scratch key and deferred cleanup, an apply rule with a fixture, and published defaults with sources. Pod startup belongs to P8 and uses an isolated kind cluster with its own `KUBECONFIG` under `tmp/`.

### Own Postgres, async payments and faults

With `failcraft up flashsale --postgres <dsn>`, Failcraft accepts loopback and private addresses. It creates and uses only the `failcraft_flashsale` schema on that instance. `failcraft down --purge` drops that schema. Keep the password out of the DSN with `PGPASSWORD` or `~/.pgpass`: pgx reads it, and Failcraft stores the resolved credentials in a file with mode 0600. On Linux, Postgres must listen on the Docker bridge as well as loopback, and `pg_hba.conf` must allow the relevant bridge addresses.

Real mode maps the design's payment options to fakepay: provider errors, unknown outcomes, rate limits, pending settlement, delayed capture, and webhook delivery. Checkout uses the payment retry and status-check settings. The run waits up to 30 seconds for settlement and records remaining scheduled work under `ledger_summary.unsettled_payments`. Active requests at the deadline fail the run. Fakepay sends each webhook copy once. Saturated checkouts can miss those deliveries, which can surface as a payment/order mismatch.

Set `faults` in the scenario JSON and pass the file to `failcraft run --scenario <file>`. Each entry has `at_ms`, a link role in `target` and a nested `kind` object. For example, `{"at_ms":500,"target":"stock_store","kind":{"kind":"pause","duration_ms":1000}}` pauses the disposable store for one second. Real mode supports latency, down, pause, kill and restart. Own Postgres accepts latency and down through its proxy.

Update `testdata/conformance/fakepay-async.json` first when changing async payment behaviour. The real-mode tests use the local `failcraft-services:dev` image. Registry publishing is a later release task.

## Kubernetes target

`failcraft up flashsale --target k8s` runs a design on failcraft's own local kind cluster (Docker only). The owner's other clusters are never in play, and the code enforces it:

- **Cluster name.** Only `failcraft-<lowercase letters, digits, ->` (at most 42 characters, `kind-failcraft-…` as the context). `FAILCRAFT_PROJECT` names it; anything else is refused with exit 2.
- **Kubeconfig.** One file per cluster, `<FAILCRAFT_HOME>/kube/<cluster>.kubeconfig` (directory 0700, file 0600, not a symlink, never under `~/.kube`). Only `internal/kube` builds a client, from that file.
- **Guard rules.** Exactly one context, `kind-failcraft-*`; an https loopback server that matches what kind itself reports; client-certificate auth only. A kubeconfig with insecure TLS, a proxy, a server-name override or an exec/auth-provider plugin is refused.
- **No bring-your-own cluster** and no `--kube-context`. `KUBECONFIG` and every `HELM_*` variable are unset before any library runs, and registry and chart fetches are anonymous.
- **`~/.kube` is never read or written.** `TestNoAmbientKubeAccess` scans `cli/` and `services/` for ambient loaders, cluster CLI names and credential keychains.
- **The one credentialed pull is Docker's.** `kind create` may `docker pull kindest/node`, and the docker CLI then uses your `~/.docker` credential helpers for docker.io. Failcraft itself uses anonymous registry and chart access only.

For contributors: `make go-vet-k8s` compiles the live-test code and runs no test. `make k8s-it` is the live suite (`cli/e2e/k8s_test.go`, presets 1 and 4, a clean second run, down versus `down --purge`, and a check that ambient config is untouched). It creates real kind clusters, so run it from your own terminal; it skips when automated. `make k8s-it` also runs from the manual `.github/workflows/k8s.yml`.

To inspect a running cluster, point your tool at failcraft's file only:

```sh
KUBECONFIG=<FAILCRAFT_HOME>/kube/failcraft-flashsale.kubeconfig <your-tool> get pods -A
```

## Add a failure scenario (story)

The easiest first contribution: turn a real, publicly documented incident into a story page. No engine changes needed.

1. Open a [scenario issue](https://github.com/chinmay29hub/failcraft/issues/new/choose) with the post-mortem link first, so we agree it fits.
2. Add research notes under `research/` citing primary sources where possible. Facts in the story come only from these notes.
3. Create `sims/flashsale/content/stories/<slug>.mdx`. Follow the frontmatter contract and body sections in [`sims/flashsale/content/stories/README.md`](sims/flashsale/content/stories/README.md): slug, title, company, year, summary, linked preset ids, tags, sources, and `verified: false` when any claim rests on secondary-only material.
4. Keep it 250 to 500 words, plain English, no logos, no quote longer than one sentence. Label anything unverified as **Unverified**, and end with the not-affiliated note from the contract.
5. Link the presets that reproduce the mechanism (ids are listed in the contract). If no preset fits, use `presets: []` and say so in the issue; a new preset is a separate, larger change.
6. Run `pnpm lint` and the web tests for the content (`pnpm --filter @failcraft/web test` if your change touches rendering). A story-only change does not alter goldens, so no engine version bump is needed.

## Determinism rules

The same request (sim, params, seed, duration, options) and engine version must give an identical `result_hash` and `output_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit.

- **Time** is integer nanoseconds (`u64`). No `f64` time inside the engine. The flow engine's rate maths may use `f64` seconds inside a tick; the clock stays integer ns.
- **Maths:** no platform transcendental functions in engine logic. Use the `libm` crate (`libm::log`, `libm::exp`, `libm::sqrt`, `libm::cos`).
- **Ordering:** never iterate a `HashMap` or `HashSet` in engine logic. Use `BTreeMap` or `Vec`.
- **Seeds** are serialized as 16-char lowercase hex strings (`"000000000000002a"`), never as JSON numbers.
- **Trace keys** (`Traceable::trace_key`) must identify the entity an event is about, not just its kind, so a change in which entity wins changes `result_hash`.
- **Metric IDs** look like `name{label="value",...}` with labels sorted by key; with no labels, just `name`.
- **JavaScript number limits:** `u64` JSON fields (`*_ns`, `duration_ms`, `max_events`, `events_processed`) must stay at or below 2^53 - 1.
- **Static site:** Next.js `output: 'export'`. No server actions, ISR, middleware or request-time route handlers. A route handler is allowed only as a static GET (`export const dynamic = "force-static"`), which `next build` writes to a file (search index, sitemap, Open Graph images).
- **Engine assets** are versioned: `/engine/<engine_version>/worker.js` and `/engine/<engine_version>/failcraft_engine_wasm_bg.wasm`, where `engine_version` is the `failcraft-engine-wasm` crate version.

## Flow engine and cross-validation

The flash sale has two engines: `exact` (every request is an event) and `flow` (a fixed-step fluid model for giant scenarios, labelled "estimated" in the UI). `make xval` (part of `make ci`, right after `make test`) runs both engines on every case in `testdata/xval/flashsale.json` (a steady 100k-buyer tier and a 1M-buyer overload tier) and checks that each listed metric agrees: `|flow − exact| ≤ max(abs, rel·|exact|)`. For `check:*` metrics the statuses must also agree: an exact `fail` needs a flow `fail` or `warn`, an exact `pass` a flow `pass` or `warn`. It prints a `case | metric | exact | flow | allowed` table.

Tolerance policy:

- Tolerances live only in `testdata/xval/flashsale.json`. Tightening one is free.
- Widening one, or moving a metric to `known_gaps`, needs a recorded ruling with the measured error and the reason.
- Never change the exact engine to make cross-validation pass; fix the flow model.
- The flow checks' interval widening (`flow::CHECK_REL`, `flow::FAIRNESS_ABS`) equals the matching `check:*` tolerances; a test asserts it.

A new box ships with an exact model, a flow model and an xval case. `xval_spec_is_consistent` fails when a preset the flow engine builds has no case.

The worker's `frames` message carries token buffer v1 (`engine/core/src/tokens.rs`). A layout change needs new magic bytes (`FCT2`) and a matching `decodeFrames` branch.

## Goldens and the engine version

Every case in `testdata/goldens/*.json` records the `engine_version` it was produced with, the `result_hash` (the event trace) and the `output_hash` (every emitted metrics bucket plus the summary). Native, wasm, engine-client and browser tests all check every case.

If your change alters any golden hash, bump the engine version (the workspace `version` in `Cargo.toml`) in the same change, then run `make goldens`. The engine version names the versioned asset path (`/engine/<engine_version>/`), so one version must never produce two different results. Tests read the expected engine version from the goldens, so a version bump needs only `make goldens`.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`, for example `feat(engine): add exponential service times` or `fix(web): keep run button enabled after error`. Common types: `feat`, `fix`, `docs`, `test`, `refactor`, `chore`, `ci`.

## Releasing

Releases so far: v0.1.0 and v0.2.0. Steps for the next release:

1. `make freeze-goldens` (once per engine version), then commit `testdata/goldens/released/<version>/`.
2. `make release-check` (needs Go; runs actionlint and GoReleaser by pinned version). `make release-snapshot` is a local dry run that publishes nothing.
3. On GitHub, open Releases > Draft a new release. Create a new tag `v<version>` (it must equal the engine version in `Cargo.toml`, for example `v0.2.0`), target `main`, write or generate the notes, and click Publish release. That is the only trigger: the `release` workflow then builds the multi-arch `failcraft-services` image, signs it with cosign, and runs GoReleaser (archives, `checksums.txt`, Homebrew cask, `install.sh` as a release asset), attaching everything to your release. Pushes never release.

Secrets and settings: `HOMEBREW_TAP_TOKEN` (a `homebrew-tap` repo).
