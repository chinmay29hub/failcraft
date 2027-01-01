# Failcraft Guide

A plain-language guide to every part of Failcraft: what it is, how the pieces fit, how to use it, and how to change it.

Sources of truth behind this guide: `Makefile`, `CONTRIBUTING.md`, `cli/cmd/failcraft/*.go`, the per-folder `README.md` files. If this guide and the code disagree, the code wins.

## Table of contents

1. [What is Failcraft](#1-what-is-failcraft)
2. [Map of the repo](#2-map-of-the-repo)
3. [How the pieces fit](#3-how-the-pieces-fit)
4. [Install and first run](#4-install-and-first-run)
5. [Using Failcraft](#5-using-failcraft)
6. [Developing Failcraft](#6-developing-failcraft)
7. [Troubleshooting FAQ](#7-troubleshooting-faq)
8. [Known limits](#8-known-limits)
9. [Glossary](#9-glossary)

---

## 1. What is Failcraft

- Failcraft lets you **build a system on a diagram and watch how it fails**.
- A **Rust engine** simulates it. It is deterministic: same inputs, same result, every time.
- The engine is compiled to **WebAssembly (wasm)**, so it runs **in your browser**. There is no server.
- A **Go CLI** (`failcraft`) can run the same design on **real containers** (Docker, or a local kind cluster) and compare real against model.
- The first lab is **FlashSale**.

### The FlashSale story (overselling)

You sell 500 phones. 2000 buyers click "buy" in the same two seconds. Each checkout does:

```
1. read stock        (stock = 1)
2. if stock > 0:
3.     write stock - 1
```

Two buyers read `stock = 1` at the same moment. Both see "1 left". Both write `0`. You sold the last phone twice. That is **overselling**.

Failcraft has 17 designs (presets) that each show one mechanism:

| Preset                      | Idea                                               |
| --------------------------- | -------------------------------------------------- |
| 01 naive read-modify-write  | Oversells. The bug above.                          |
| 02 select for update        | Correct, but buyers queue on one row lock.         |
| 04 conditional update       | Correct, simple atomic decrement.                  |
| 08 redis queue              | Put a queue in front.                              |
| 09 waiting room, 10 lottery | Shape traffic before it hits the store.            |
| 11 to 17                    | Kubernetes failures (autoscaler, probes, retries). |

Try it: open the workspace, pick preset 01, press **Run**. The `oversold` check fails. Pick preset 04, run again. It passes.

---

## 2. Map of the repo

Everything below is at the repo root `/Users/chinmaysonawane/projects/failcraft`.

### `schema/`

Rust types that define every file and message format (the single source of truth). Example: `schema/src/flashsale/design.rs` defines the box types. `make schema` turns them into `schema/generated/*.schema.json` and TypeScript types in `packages/schema-ts`.

### `engine/`

The simulation engine, in five crates:

| Folder            | Crate                   | Job                                                        |
| ----------------- | ----------------------- | ---------------------------------------------------------- |
| `engine/core`     | `failcraft-engine-core` | Clock (integer nanoseconds), RNG, event scheduler, metrics |
| `engine/flow`     | `failcraft-engine-flow` | Fast "fluid" engine primitives for huge scale              |
| `engine/registry` | `failcraft-registry`    | The list of runnable sims (`SIMS` table in `src/lib.rs`)   |
| `engine/wasm`     | `failcraft-engine-wasm` | wasm-bindgen build used by the browser                     |
| `engine/wasi`     | `failcraft-engine-wasi` | WASI build the Go CLI runs through wazero                  |

### `sims/`

The simulations themselves.

- `sims/toy/model`: a tiny M/M/1 queue, used to prove the engine matches queueing theory.
- `sims/flashsale/model`: the FlashSale Rust model (exact and flow). Example file: `src/checks.rs` holds the six correctness checks.
- `sims/flashsale/ui`: TypeScript logic for the FlashSale workspace (validation, hints, presets, result parsing).
- `sims/flashsale/content`: MDX stories (`stories/`) and box reference pages (`boxes/`).

### `packages/`

Shared TypeScript packages (pnpm): `schema-ts` (types), `engine-wasm` (wasm build output in `pkg/`, generated), `engine-client` (web worker and client that talk to the wasm engine).

### `apps/web/`

The Next.js static website and the workspace UI at `/sim/flashsale/`. Routes live in `app/`, components in `components/`, workspace state in `lib/workspace/`, docs pages in `content/docs/`, Playwright tests in `e2e/`, unit tests in `test/`.

#### Deploying on Vercel

The Vercel GitHub app builds the site on every push. Vercel's build image has no Rust, and the site needs the engine wasm, so `apps/web/vercel.json` runs two scripts:

- `scripts/vercel-install.sh` installs the Rust version from `rust-toolchain.toml`, the `wasm32-unknown-unknown` target and the `wasm-bindgen` version from `Cargo.lock` (a prebuilt binary), then `pnpm install`.
- `scripts/vercel-build.sh` runs `make engine-assets`, then the site build.
- `scripts/vercel-ignore.sh` is the Ignored Build Step (`ignoreCommand` in `apps/web/vercel.json`). A push that changes only the CLI, services, docs or similar is skipped; changes under `apps/web`, `packages`, `sims`, `engine`, `schema`, the Rust and pnpm lockfiles or the Vercel scripts build. It compares with the last successful deploy and builds when it cannot tell.

Rust and the build `target/` live under `.vercel/cache/`, the one path Vercel keeps between builds, so only the first build is slow.

Project settings you must set by hand in the Vercel dashboard:

1. **Root Directory** = `apps/web` (so Vercel finds `vercel.json` and detects Next.js). Leave "Include files outside the root directory" on.
2. **Environment variable** `NEXT_PUBLIC_FAILCRAFT_ANALYTICS=1` turns the analytics component on. Also click **Enable** under the project's Analytics tab. Hobby includes 50,000 events a month.

### `cli/`

The `failcraft` Go CLI. `cli/cmd/failcraft` is the command tree. `cli/internal/*` are the packages behind it (`flashsale` maps a design to containers, `run` runs one real run, `server` is the local API, `kube` is the Kubernetes client, `calibrate` measures a stack). `cli/e2e` is the real-mode test suite.

### `services/`

Go programs that run **inside** the real containers: `checkout` (the shop code) and `fakepay` (a fake payment provider). Built into one image, `failcraft-services:dev`.

### `testdata/`

Shared JSON used by Rust, TypeScript and Go tests:

- `flashsale/presets/` (17 designs), `flashsale/scenarios/` (traffic), `flashsale/profiles/published.json`, `flashsale/catalogue.json`, `flashsale/box-defaults.json`
- `goldens/` (frozen hashes that prove determinism)
- `conformance/` (behaviour vectors for the model and the real services)
- `xval/` (flow-vs-exact tolerances), `real/`, `calibration/`

### `scripts/`

Node scripts: `engine-archive.mjs` (keeps old engine versions downloadable) and tests for `install.sh`.

### `research/`

Condensed research notes (technology and incident research) that the box pages cite as sources. Dated snapshots, not specs.

### `.github/`

CI: `workflows/ci.yml`, `real-infra.yml`, `k8s.yml`, `release.yml`, `codeql.yml` (the site is deployed by the Vercel GitHub app).

### Root files

`Makefile` (all tasks), `Cargo.toml` (Rust workspace, engine version lives here), `package.json` + `pnpm-workspace.yaml` + `turbo.json` (JS workspace), `biome.json` (lint/format), `rust-toolchain.toml`, `go.work`, `install.sh` (CLI installer), `CONTRIBUTING.md`, `engine-archive.json`.

Generated or throwaway folders (do not edit): `target/`, `node_modules/`, `apps/web/out/`, `apps/web/public/engine/`, `packages/engine-wasm/pkg/`, `tmp/`, `bin/`.

---

## 3. How the pieces fit

```
 schema/ (Rust types)
    |  make schema
    v
 schema/generated/*.json --> packages/schema-ts (TS types)
    |
    v
 engine/core + engine/flow     sims/flashsale/model (exact + flow)
        \                       /
         v                     v
          engine/registry  (SIMS table: which sims exist)
           |                     |
     wasm-bindgen             WASI (wasm32-wasip1)
           |                     |
 packages/engine-wasm      cli/internal/engine (wazero)
           |                     |
 packages/engine-client     cli  --- up/run --->  Docker Compose or kind
 (web worker)                 |                      |
           |                  |                      v
           v                  |               services/ (checkout, fakepay)
      apps/web  <-- local API + embedded UI --------/
   (browser, static site)
```

Key ideas:

- **Exact engine**: every request is an event. Precise, up to about 1M buyers.
- **Flow engine**: a fixed-step fluid approximation for giant scenarios. Labelled "estimated" in the UI.
- **Same checks everywhere**: `sims/flashsale/model/src/checks.rs` judges both the model and real runs (real mode builds the same "facts" from the database).
- **Goldens** (`testdata/goldens/*.json`): each case stores a request and the expected `result_hash` and `output_hash`. Native Rust, wasm in Node, and Chromium/Firefox/WebKit must all produce identical hashes.
- **Conformance** (`testdata/conformance/*.json`): take a preset, patch it (for example `/boxes/3/isolation`), run, assert the checks. The model tests and the real services share these.
- **xval** (`make xval`): runs flow and exact on the same scenarios and checks they agree within tolerances in `testdata/xval/flashsale.json`.
- **Engine assets**: the browser loads `/engine/<engine_version>/worker.js` and `failcraft_engine_wasm_bg.wasm`. The version is the workspace `version` in `Cargo.toml`. One version must never produce two different results.
- **Real mode**: the CLI embeds the WASI engine, the web UI and the presets. It turns the design into containers, fires real traffic, collects metrics, judges them with the same checks, and compares with the model prediction.

---

## 4. Install and first run

### Toolchain

| Tool                     | Version                                        | Why            |
| ------------------------ | ---------------------------------------------- | -------------- |
| Rust (via rustup)        | pinned 1.99.1 by `rust-toolchain.toml`         | engine, schema |
| wasm-bindgen-cli         | same version as `wasm-bindgen` in `Cargo.lock` | browser wasm   |
| Node                     | 22.12 or newer (`.nvmrc` says 26)              | web app        |
| pnpm                     | 11.22.0                                        | JS workspace   |
| Go                       | 1.26                                           | CLI, services  |
| golangci-lint            | v2.15.0                                        | Go lint        |
| Docker + Compose 2.23.1+ | 8 GB RAM recommended                           | real mode only |

One command installs most of it:

```sh
make setup
```

It adds the wasm targets, installs `wasm-bindgen-cli`, installs golangci-lint, runs `pnpm install`, and installs Playwright browsers.

### A. Web only (no Docker)

```sh
make engine-assets                       # build wasm + worker into apps/web/public/engine/
pnpm --filter @failcraft/web dev         # open http://127.0.0.1:3000
```

Open `/sim/flashsale/`, pick a preset, press **Run** (or Ctrl/Cmd + Enter).

### B. CLI only (build it)

```sh
make cli            # builds the embedded assets, then bin/failcraft
./bin/failcraft --help
```

`make cli` calls pnpm (it builds the site to embed), so Node must be on your `PATH`. Pass a version with `make cli VERSION=v0.2.0`.

A one-line installer for released binaries exists (`install.sh`, env vars `FAILCRAFT_VERSION`, `FAILCRAFT_INSTALL_DIR`). Since v0.1.0 the CLI is published (Homebrew cask and `install.sh`); build from source when you work on the CLI itself.

### C. Real mode with Docker

```sh
make cli services-image                  # bin/failcraft + the failcraft-services:dev image
./bin/failcraft doctor flashsale         # can this machine run it?
./bin/failcraft up flashsale --design 1  # start containers, open the lab UI
./bin/failcraft run flashsale            # run + judge
./bin/failcraft down                     # stop (add --purge to delete data)
```

`up` shows what it will start, download size and RAM needed, then asks you to confirm (`--yes` skips the question).

### D. Kubernetes (failcraft's own kind cluster)

```sh
./bin/failcraft doctor flashsale --target k8s
./bin/failcraft up flashsale --target k8s --profile lean   # lean = 1 node, full = 3 nodes
```

Failcraft only ever creates and uses a cluster named `kind-failcraft-*`. It never uses your `~/.kube` or other clusters. `make k8s-it` (live kind test suite) is owner-only; do not run it casually.

`failcraft run` works for async designs (Valkey stock, queue, workers, relay, reconciler, expiry) on this target as on Docker. Each run port-forwards the stores, seeds the stock, purges the queue and resets and starts every worker pod through the API server, so a second run starts clean. Worker pods the autoscaler (HPA or KEDA) adds mid-run start consuming at once. Each store (stock KV, queue, pooler) sits behind a local relay that re-forwards to the replacement pod when its pod is killed or restarted mid-run, and the run then bounces the Toxiproxy proxies in front of that store, whose connections to the dead pod are half open. A store pod killed between runs, or mid-run (the `kill` fault on the stock store, or a deleted queue pod), does not fail the run: workers and the relay declare the lost queue or stream again, and the next run seeds the stock again. The data in memory (Valkey stock, queued messages) is gone, so a mid-run kill shows as lost work in the result, not as an error. The first connection to a pod killed without a grace period can stall for up to about two minutes (the Service still routes to the dead pod and Toxiproxy waits for the dial), so the run waits up to three minutes to settle and a start right after a kill can pause. The CDC relay (Debezium), Kafka, NATS, SQS (ElasticMQ), PgBouncer and `order_saga` run on this target as on Docker. A Kubernetes run needs `--max-lag` of a few seconds on a laptop.

The "render-only" path (`make go-vet-k8s`) only compile-checks the k8s code and touches no cluster.

---

## 5. Using Failcraft

### 5.1 Web workspace tour

Page: `/sim/flashsale/`. Six tabs: **Workspace, Experiments, Compare, Runs, Calibration, Report**.

- **Presets.** The strategy dropdown at the top lists all 17 presets. Choosing one loads that design. The menu groups them: Broken baseline (01 fails on purpose), Fixes (02 to 06), Trade-offs (07 and 08 still fail the Undersold check by design) and Kubernetes incidents (11 to 17, where every check passes and the damage shows in latency and pod charts). The line under the title says what to expect. Edits make it a "Custom design".
- **Canvas and inspector (Workspace tab).** Boxes (buyers, load balancer, checkout, postgres, payment...) are on the canvas. Click a box to edit its settings in the inspector. Settings come from the schema, so every field is validated. Invalid designs disable **Run** and say why.
- **Run.** The Run button (or Ctrl/Cmd + Enter). Results show stat cards (orders, oversold, stock left, p99, pool wait, rejected), a timeline, six correctness checks and an event list. Editing the design after a run greys the old numbers as stale.
- **Seed and engine.** The header has a seed control and an exact/flow switch. Same seed, same design, same result.
- **Share.** The **Share** button builds a link. The design travels in the URL fragment (gzip + base64url, size capped). No server stores it. You can also deep-link a preset: `/sim/flashsale/#preset=04-conditional-update`. A link only loads the design; press Run to simulate. Fragment keys are parsed in `apps/web/lib/workspace/fragment.ts`.
- **Compare.** Pick two saved runs and see them side by side.
- **Experiments.** Sweep one or more settings across values (for example `pool_size` 5, 10, 20) and see results as a table/chart.
- **Calibration.** Import a profile file written by `failcraft calibrate` and **Apply to design** so the model uses measured Postgres and HTTP hop numbers.
- **Runs.** Saved runs (stored in your browser, IndexedDB). **Import file** loads a `.failcraft-run.json.gz` exported from real mode. Imported real runs are labelled _measured (real)_.
- **Report.** Builds a Markdown report with a diagram.
- **Embed.** `/embed` shows a design for other sites to embed.

### 5.2 CLI commands

Binary: `./bin/failcraft`. Commands (all verified in `cli/cmd/failcraft/`):

| Command                   | What it does                                        | Flags                                                                                                                                                                                                                                                                                                                          |
| ------------------------- | --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `up <sim>`                | Start the design's containers                       | `--design` (preset number, id, or path to a design file; default `1`), `--target docker\|k8s`, `--profile lean\|full`, `--yes`, `--no-ui`, `--observability` (adds Grafana LGTM), `--postgres <dsn>`, `--mysql <dsn>` (use your own local DB), `--opt-in a,b` (non-OSI or heavy images), `--emulate-amd64` (arm64 hosts, slow) |
| `run [sim]`               | Run the design on the stack that is up and judge it | `--scenario` (name or file; default `alibaba-2012-mini`), `--seed` (hex, default `2a`), `--duration-ms` (default 10000), `--max-lag` (default 50ms), `--json`, `--fail-on-check` (exit `4` when a check fails), `--profile` (default `auto`; or `published`, a profile name or id, or a `.json` path)                          |
| `ui [sim]`                | Serve the web UI for the running stack              | `--no-open`, `--ui-port`, `--dev-ui <url>`                                                                                                                                                                                                                                                                                     |
| `down [sim]`              | Stop containers                                     | `--purge` (also delete data), `--yes`                                                                                                                                                                                                                                                                                          |
| `list`                    | Show sims, designs, the running stack and past runs | none                                                                                                                                                                                                                                                                                                                           |
| `export [run-id\|latest]` | Write a saved run to a file                         | `-o, --output` (default `./<id>.failcraft-run.json.gz`), `--force` (replace an existing file)                                                                                                                                                                                                                                  |
| `prune`                   | Remove images failcraft pulled or built             | `--yes`                                                                                                                                                                                                                                                                                                                        |
| `doctor [sim]`            | Pre-flight checks                                   | `--design`, `--target`, `--profile`                                                                                                                                                                                                                                                                                            |
| `calibrate [sim]`         | Measure Postgres and HTTP hop time, save a profile  | `--quick` (faster, less accurate), `--out <file>`, `--name <name>`                                                                                                                                                                                                                                                             |

Examples:

```sh
./bin/failcraft list
./bin/failcraft up flashsale --design 4 --yes --no-ui
./bin/failcraft run flashsale --scenario alibaba-2012-mini --seed 2a --duration-ms 5000 --json > run.json
./bin/failcraft export latest -o my-run.failcraft-run.json.gz
./bin/failcraft down --purge --yes
```

Exit codes: `0` success, `1` generic error, `2` a refused policy or a bad flag (own-instance rules, invalid cluster name, pre-flight blockers), `3` the traffic generator could not keep up (`--max-lag`) or overloaded, `4` a correctness check failed (only with `run --fail-on-check`). A finished run exits `0` whatever its checks say, so use `--fail-on-check` in CI.

Environment variables you may meet: `FAILCRAFT_HOME` (where state lives; default is your user config dir `/failcraft`), `FAILCRAFT_PROJECT` (Compose project or cluster name, must look like `failcraft-...` for k8s), `PGPASSWORD` (keeps your password out of the `--postgres` DSN).

### 5.3 Real mode flow

```
doctor  ->  up --design N  ->  run  ->  (calibrate)  ->  export  ->  down [--purge]  ->  prune
```

1. `up` checks Docker, prints services, download size and RAM, asks to confirm.
2. It starts only what the design needs, waits for health, opens the UI.
3. `run` sends real traffic, collects metrics, judges with the six checks, and shows predicted vs measured.
4. `calibrate` then `run --profile <id or name>` predicts with this machine's measured Postgres times; compare with `--profile published`, as it is not always closer.
5. `export latest` then import the file in the web **Runs** tab.

Faults: add `faults` to a scenario JSON and pass it with `--scenario`. Example entry (from `CONTRIBUTING.md`):

```json
{ "at_ms": 500, "target": "stock_store", "kind": { "kind": "pause", "duration_ms": 1000 } }
```

Real mode supports latency, down, pause, kill, restart.

Using your own Postgres:

```sh
PGPASSWORD=secret ./bin/failcraft up flashsale --postgres "postgres://me@127.0.0.1:5432/postgres"
```

Failcraft only touches the schema `failcraft_flashsale`. `down --purge` drops it. Loopback and private addresses only.

### 5.4 Design file format

A design is JSON with two arrays: `boxes` and `links`. A scenario is separate JSON. Pass a design file with `up --design ./mine.json` (a file that is not a preset number or id is read as a path) and a scenario with `run --scenario ./traffic.json`.

Small complete design (this is preset 04, trimmed to the essentials; see `testdata/flashsale/presets/04-conditional-update.json` for the full file):

```json
{
  "boxes": [
    { "id": "buyers", "kind": "buyers" },
    { "id": "lb", "kind": "load_balancer", "algorithm": "round_robin" },
    {
      "id": "checkout",
      "kind": "checkout",
      "replicas": 2,
      "threads_per_replica": 8,
      "pool_size": 10,
      "app_time": { "kind": "log_normal", "median_ns": 2000000, "sigma": 0.5 },
      "idempotency": true,
      "per_user_limit_check": "unique_constraint",
      "db_timeout_ms": 5000,
      "retry": {
        "max_attempts": 3,
        "backoff": { "kind": "exponential", "base_ms": 50, "cap_ms": 500 }
      }
    },
    {
      "id": "pg",
      "kind": "postgres",
      "isolation": "read_committed",
      "max_connections": 100,
      "cpu_cores": 4,
      "stmt_time": { "kind": "exponential", "mean_ns": 300000 },
      "commit_time": { "kind": "exponential", "mean_ns": 1000000 },
      "strategy": { "kind": "conditional_update" }
    },
    {
      "id": "pay",
      "kind": "payment",
      "latency": { "kind": "log_normal", "median_ns": 120000000, "sigma": 0.4 },
      "fail_prob": 0.02,
      "timeout_ms": 2000
    }
  ],
  "links": [
    { "from": "buyers", "to": "lb", "role": "http" },
    { "from": "lb", "to": "checkout", "role": "http" },
    { "from": "checkout", "to": "pg", "role": "stock_store" },
    { "from": "checkout", "to": "pay", "role": "payment_provider" }
  ]
}
```

Rules of thumb:

- Every box has a unique `id` and a `kind`.
- A link has `from`, `to`, and a `role` (like `http`, `stock_store`, `payment_provider`).
- Times in the model are integer **nanoseconds** (`median_ns: 2000000` is 2 ms). Some settings use `_ms`.
- Unknown fields are rejected (`deny_unknown_fields`). A typo gives an error.
- Validation errors start with the box id, for example `checkout: ...`.

Scenario example (`testdata/flashsale/scenarios/alibaba-2012-mini.json`):

```json
{
  "skus": [{ "id": "sku-0", "stock": 500, "per_user_limit": 1 }],
  "buyers": {
    "count": 2000,
    "arrival": { "kind": "spike", "window_ms": 2000 },
    "double_click_prob": 0.05,
    "double_click_delay": { "kind": "uniform", "min_ns": 50000000, "max_ns": 300000000 },
    "think_time": { "kind": "constant", "ns": 0 },
    "retry": {
      "max_attempts": 3,
      "backoff": { "kind": "full_jitter", "base_ms": 200, "cap_ms": 2000 }
    },
    "timeout_ms": 10000
  },
  "payment_window_ms": 900000
}
```

The web app also saves a **design file** (`schema/src/design_file.rs`): `{schema_version, name, preset?, request, layout}`. `request` is the exact engine input (`sim`, `engine`, `seed`, `duration_ms`, `params`); `layout` only holds canvas positions. The CLI also accepts a bare design on import.

Seeds are 16-character lowercase hex **strings**, never numbers, for example `"000000000000002a"`.

### 5.5 The box catalogue

Box kinds (from `schema/src/flashsale/design.rs`, reference pages in `sims/flashsale/content/boxes/`):

| Category   | Kinds                                                                                            |
| ---------- | ------------------------------------------------------------------------------------------------ |
| Traffic    | `buyers`, `bots`, `dns` (docs page; check schema for current config)                             |
| Edge       | `cdn`, `bot_filter`, `rate_limiter`, `waiting_room`, `lottery`, `load_balancer`                  |
| Services   | `checkout`, `payment`, `worker`, `outbox_relay`, `reconciler`, `reservation_expiry`              |
| Data       | `postgres`, `mysql`, `distributed_sql`, `nosql`, `cache_kv`, `queue_stream`, `connection_pooler` |
| Kubernetes | `cluster`, `deployment`, `autoscaler`, `health_probes`, `gateway`, `service_mesh`, `chaos`       |

Each box has a default technology and alternatives. What runs for real is in `apps/web/content/docs/real-catalogue.mdx`, for example `cache_kv`: Valkey (default), Redis, Memcached; `queue_stream`: RabbitMQ (default), Kafka, NATS, Redis Streams. Technologies such as Aurora, Spanner, Cassandra LWT, Dragonfly are **model-only**.

**Add a box to a design**: in the workspace use the box list on the canvas. In a file, append an object to `boxes` and a link to `links`. Example: put a cache in front of the stock check by adding

```json
{ "id": "cache", "kind": "cache_kv" }
```

then a link `{ "from": "checkout", "to": "cache", "role": "..." }`. Get the exact role and fields from `testdata/flashsale/box-defaults.json` and a preset that uses the box (preset 08 uses a queue; presets 05 to 10 use the stores and async boxes). If you get a role wrong, the validator error names it.

The six correctness checks: `oversold`, `undersold`, `duplicate_orders`, `per_user_limit`, `payment_order_match`, `fairness`.

---

## 6. Developing Failcraft

### 6.1 Makefile targets

| Target                                  | What it does                                                                                |
| --------------------------------------- | ------------------------------------------------------------------------------------------- |
| `make setup`                            | wasm targets, wasm-bindgen-cli, golangci-lint, pnpm install, Playwright                     |
| `make schema` / `schema-check`          | Regenerate / verify JSON Schemas and TS types                                               |
| `make wasm`                             | Build the browser wasm into `packages/engine-wasm/pkg`                                      |
| `make wasi`                             | Build the WASI engine for the CLI                                                           |
| `make engine-assets`                    | `wasm` plus the worker bundle (needed before web build/tests)                               |
| `make test`                             | `cargo test --workspace`, engine assets, then `pnpm -r test`                                |
| `make e2e`                              | Build site, run Playwright (chromium, firefox, webkit)                                      |
| `make visual` / `visual-update`         | Screenshot baselines (Chromium, per platform, not in CI)                                    |
| `make lighthouse`                       | Lighthouse audit of the static export on port 4173                                          |
| `make goldens`                          | Regenerate golden hashes (`UPDATE_GOLDENS=1`)                                               |
| `make perf`                             | Release-mode perf smoke (default scenario under 1 s)                                        |
| `make xval`                             | Flow vs exact cross-validation                                                              |
| `make ci`                               | fmt, clippy, schema-check, test, xval, typecheck, lint, e2e, go-lint, go-test, scripts-test |
| `make cli` / `cli-assets`               | Build `bin/failcraft` and what it embeds (`cli-wasm`, `cli-sims`, `cli-web`)                |
| `make go-test` / `go-lint`              | Go unit tests with `-race` / golangci-lint in `cli/` and `services/`                        |
| `make go-integration`                   | Go `-tags integration` tests on real DBs (Docker)                                           |
| `make services-image` / `patroni-image` | Build `failcraft-services:dev` / `failcraft-patroni:dev`                                    |
| `make e2e-real`                         | Real-mode definition-of-done suite (Docker, about 10 min)                                   |
| `make nightly-real`                     | Calibrate, run the real suite, write accuracy report to `tmp/nightly/`                      |
| `make go-vet-k8s`                       | Compile-check the `k8s` build tag; runs nothing                                             |
| `make k8s-it`                           | Owner only: live kind suite                                                                 |
| `make scripts-test`                     | `node --test scripts/*.test.mjs`                                                            |

Other useful commands: `pnpm typecheck`, `pnpm lint` (biome), `pnpm --filter @failcraft/web dev`, `pnpm --filter @failcraft/sim-flashsale-ui test`, `cargo test --locked -p failcraft-sim-flashsale`.

### 6.2 Add a new box kind or technology (checklist)

A new box ships with an exact model, a flow model and an xval case. Walk the layers in this order:

1. **Schema.** Add a config struct and a `BoxConfig` variant in `schema/src/flashsale/design.rs` (tag is the snake_case `kind`). Prefer optional fields, because removing or changing a field breaks shared links. Then `make schema`. Commit the regenerated `schema/generated/` and `packages/schema-ts/src/generated.ts`.
2. **Model, exact.** Add behaviour in `sims/flashsale/model/src/` (new file, wire it in `model.rs`). All randomness goes through named engine RNG streams. Metric ids are formatted only in `metrics.rs`.
3. **Validation.** Rules in `sims/flashsale/model/src/validate.rs` (errors prefixed with the box id). Mirror them in `sims/flashsale/ui/src/validate.ts`; the pinned messages are in `sims/flashsale/ui/test/validation-vectors.json`.
4. **Model, flow.** Add the flow version under `sims/flashsale/model/src/flow/`. Add a case to `testdata/xval/flashsale.json`. `xval_spec_is_consistent` fails when a preset the flow engine builds has no case.
5. **UI hints.** Labels and widgets in `sims/flashsale/ui/src/hints.ts`; catalogue, capabilities, groups and roles in `catalogue.ts`, `capabilities.ts`, `groups.ts`, `roles.ts`; defaults in `testdata/flashsale/box-defaults.json`.
6. **Metrics in the UI.** Only `sims/flashsale/ui/src/metrics.ts` knows metric names.
7. **Catalogue.** Add entries (kind, tech, status, labels, real support) to `testdata/flashsale/catalogue.json`. It is checked by `apps/web/test/catalogue-manifest.test.ts`.
8. **Docs.** Add `sims/flashsale/content/boxes/<kind>.mdx` following `sims/flashsale/content/boxes/README.md` (frontmatter and five H2 sections in order). Update `apps/web/content/docs/real-catalogue.mdx` if it runs for real.
9. **Golden.** Add a preset or request to the matching file in `testdata/goldens/`, run `make goldens`, review the diff. If any existing hash moved, bump the engine `version` in the root `Cargo.toml` first.
10. **Conformance.** Append cases to `testdata/conformance/flashsale*.json` (preset + patch + expected check status).
11. **Real renderer (optional).** Register a renderer in `cli/internal/flashsale/` (`register(KindTech{...})` in an `init()`; see `render_*.go`, `kvstores.go`). Pin images in `cli/internal/images/images.json` (maintainer tool `cli/cmd/pin-images`). If the service behaviour changes, update `testdata/conformance/*.json` first, then `services/`.
12. **Tests.** Add a Rust test in `sims/flashsale/model/tests/`, a TS test if you touched `sims/flashsale/ui`, and run the pyramid in 6.5.

### 6.3 Small recipes

**Add a preset.**

1. Create `testdata/flashsale/presets/NN-name.json` (unique number prefix; the CLI finds presets by `NN-*.json`). Copy a similar preset.
2. Import it in `sims/flashsale/ui/src/presets.ts` (presets are imported by name there).
3. Add golden and conformance cases, run `make goldens`.
4. A story can reference it by id in its `presets:` list.

**Add a scenario.** Drop `testdata/flashsale/scenarios/<id>.json`, register it in the `SCENARIOS` map in `presets.ts` if the site should offer it. The CLI embeds the folder through `make cli-sims`.

**Add a story.** Create `sims/flashsale/content/stories/<slug>.mdx`. The slug must equal the filename. Follow `stories/README.md` (frontmatter fields, the five sections in order, 250 to 500 words, sources, the non-affiliation line). `make test` and the site build reject a broken contract and name the file.

**Add a docs page.** Create `apps/web/content/docs/<name>.mdx` with `title` and `description` frontmatter, then add `<name>` to the `pages` list in `apps/web/content/docs/meta.json`.

**Add a correctness check.** Checks are one pure function over `CheckFacts` in `sims/flashsale/model/src/checks.rs`. Add a `CheckId` in `schema/src/flashsale/output.rs`, compute it there, and read facts from `truth.rs`. Real mode uses the same function, so also feed the fact from the real run (`cli/internal/run`). Run `make schema`, update UI labels, goldens, conformance and the Concepts doc table.

**Add a metric.** Emit it in the model, with an id like `name{label="value"}` (labels sorted). Add its label and formatting in `sims/flashsale/ui/src/metrics.ts`. For real mode, collect it in `cli/internal/run/metrics.go`. Adding metrics changes `output_hash`, so goldens move and the engine version bumps.

### 6.4 Determinism rules and seeds

Same request plus same engine version must give identical `result_hash` and `output_hash` natively, in wasm, and in all three browsers.

- Time is integer nanoseconds (`u64`). No `f64` time in the engine.
- No platform maths: use the `libm` crate.
- Never iterate `HashMap` or `HashSet` in engine logic. Use `BTreeMap` or `Vec`.
- Seeds are 16-hex-char strings.
- `u64` JSON fields must stay at or below 2^53 - 1 (JS number limit).
- Trace keys must name the entity, not only the kind.
- The static site uses `output: 'export'`: no server actions, middleware or request-time handlers.
- If your change alters a golden hash: bump `version` in root `Cargo.toml`, then `make goldens`, then review the diff. Never hand-edit hashes.
- xval tolerances live only in `testdata/xval/flashsale.json`. Never change the exact engine to make xval pass; fix the flow model.

Example: same run twice in the browser lab gives the same hashes at `/lab/run/` (checked by `apps/web/e2e/determinism.spec.ts`).

### 6.5 Testing pyramid: what to run when

| Layer                              | Command                                                            | When                                              |
| ---------------------------------- | ------------------------------------------------------------------ | ------------------------------------------------- |
| Rust unit and model tests, goldens | `cargo test --locked --workspace`                                  | Any Rust, schema or testdata change               |
| One Rust crate                     | `cargo test --locked -p failcraft-sim-flashsale`                   | Fast loop while editing the model                 |
| JS unit (Vitest)                   | `make test` (or `pnpm -r test` after `make engine-assets`)         | Any TS change                                     |
| Types and lint                     | `pnpm typecheck`, `pnpm lint`, `cargo fmt --check`, `cargo clippy` | Before every PR                                   |
| Cross-validation                   | `make xval`                                                        | Any flow or exact model change                    |
| Go unit                            | `make go-test`                                                     | Any CLI or services change                        |
| Go lint                            | `make go-lint`                                                     | Same                                              |
| Playwright e2e (3 browsers)        | `make e2e`                                                         | UI, content, routing, determinism                 |
| Visual                             | `make visual`                                                      | UI looks changed; `make visual-update` to rebless |
| Go integration                     | `make go-integration`                                              | Real DB, broker, Compose rendering (needs Docker) |
| Real e2e                           | `make e2e-real`                                                    | Real-mode behaviour (Docker, about 10 min)        |
| Nightly accuracy                   | `make nightly-real`                                                | Model-versus-real accuracy                        |
| k8s compile check                  | `make go-vet-k8s`                                                  | Touching k8s-tagged Go                            |
| k8s live                           | `make k8s-it`                                                      | Owner only                                        |
| Everything CI runs                 | `make ci`                                                          | Before opening a PR                               |

`make e2e` also enforces a 300 KiB gzip budget for the initial JS of each public page and a 1.5 MiB gzip budget for the browser engine.

### 6.6 CI jobs (`.github/workflows/`)

| Workflow / job                        | When                               | What                                                         |
| ------------------------------------- | ---------------------------------- | ------------------------------------------------------------ |
| `ci.yml` job `ci`                     | pull request, manual (push is off) | Toolchains, then `make ci`                                   |
| `real-infra.yml` job `real-mode`      | manual only (pick suite)           | `make cli-assets services-image go-integration nightly-real` |
| `real-infra.yml` job `catalogue-real` | manual only (pick suite)           | Runs `TestCatalogueConformanceOnRealInfra`                   |
| `k8s.yml`                             | manual                             | `make k8s-it` on kind                                        |

Commit style: Conventional Commits, for example `feat(engine): add exponential service times`.

---

## 7. Troubleshooting FAQ

**The web app says the engine or wasm is missing.**
Run `make engine-assets`. The wasm and worker are generated, not committed. Also check `wasm-bindgen --version` matches the `wasm-bindgen` version in `Cargo.lock`. `make setup` installs the right one.

**`go build` or `go test` in `cli/` says assets are missing.**
`cli/internal/assets/dist/` is build output. Run `make cli-wasm cli-sims` (and `make cli-web` for the UI), or just `make cli`.

**Playwright Firefox exits with "Could not find profile folder" (macOS).**
Seen on macOS 27 / arm64 with Playwright 1.65.1 (firefox build 1572, Firefox 159 Nightly.app). A clean re-install, `xattr -cr`, a fresh `-profile` dir, a copy of the app and `HOME`/`MOZ_*` overrides did not help; it fails the same from a plain Terminal and with `firefox -CreateProfile`, so Firefox cannot create or use any profile on that host (likely OS or device policy). Not a repo bug. Run Firefox in CI (`ci.yml` installs all browsers and `make ci` runs `make e2e`), or locally use `--project=chromium --project=webkit`.

**`make lighthouse` says port 4173 is already serving.**
Something is on that port (a previous `serve` or the Playwright server). Stop it, then retry. `make lighthouse` also needs `make e2e` or a site build first (`apps/web/out/index.html`).

**`failcraft up` is refused for lack of RAM.**
Raise Docker's memory (8 GB recommended). TiDB needs about 4 GiB free alone. Distributed SQL stacks do not run side by side on a 16 GiB machine. `failcraft doctor flashsale --design N` tells you before you start.

**Vitess or other amd64-only images on an Apple silicon Mac.**
Add `--emulate-amd64` (slow) and `--opt-in vitess`.

**A technology "runs in simulation only".**
It is model-only. See the catalogue table in `real-catalogue.mdx`.

**Docker Desktop licence worries.**
Colima, Rancher Desktop (dockerd), or Docker Engine on Linux all work.

**Playwright on macOS: Firefox or WebKit failures.**
Re-run `pnpm --filter @failcraft/web exec playwright install`. Run a single browser: `pnpm --filter @failcraft/web e2e -- --project=chromium`. If browser versions fail on a very new OS, test with Chromium first.

**`make visual` fails on my machine.**
Baselines are per platform (Chromium on darwin) and are not in CI. Use `make visual-update` only when the change is intended, and review the PNG.

**`make schema-check` fails in CI.**
Run `make schema` and commit the regenerated files.

**A golden test fails after my change.**
Your change altered behaviour. Bump the engine version in root `Cargo.toml`, run `make goldens`, review the diff.

**`pnpm` or Node version errors.**
Use Node 22.12 or newer (`nvm use`), and pnpm 11.22.0 (`npm i -g pnpm@11.22.0`).

**`down` did not remove my data.**
`down` stops containers. Use `down --purge` for volumes and saved state. `prune` removes images.

**Exit code 3 from `run`.**
The load generator fell behind (`--max-lag`) or overloaded. Use a smaller scenario, a shorter `--duration-ms`, or close other heavy programs.

---

## 8. Known limits

Honest status (from `apps/web/content/docs/run-locally.mdx`, `.github/WORKFLOWS.md`):

- **The CLI is an early release (v0.2.0).** The docs page says command names may change.
- **`order_saga`** runs on Docker and on Kubernetes. The Temporal dev server and the `saga` worker (`services/cmd/saga`) run for real on Compose, and `p04-order-saga-retries-and-cancels` passes on real containers. On kind the same design (Postgres `cpu_cores` 2) confirmed 498 of 500 orders, with `retries_total` 200 and `compensations_total` 209 in two runs, but on a laptop the Temporal dev server saturates, so most requests time out at 10 s. The saga worker calls the checkout Service back (confirm and cancel go to the store, so any replica serves them). With `slots` set the worker caps its activity slots and exports `task_queue_backlog` and `activity_slots_busy`; schedule-to-start latency has no metric of its own.
- **Real catalogue conformance e2e** is `TestCatalogueConformanceOnRealInfra` in `cli/e2e/catalogue_conformance_test.go`; two cases carry recorded skip or judging notes.
- **RAM measurement is pending.** `cli/e2e/measured-ram.json` needs `FAILCRAFT_MEASURE=1 make e2e-real`; some memory figures are estimates.
- **Many technologies are Docker-only for now**, not Kubernetes (see the catalogue table). The Kubernetes `gateway` takes `tech` `envoy_gateway` or `traefik` (`kube up` installs the matching controller; the Traefik and Argo Rollouts paths are render-tested only, never run on a real cluster by the test suite). Argo Rollouts `canary` and `blue_green` run on Kubernetes only: a bad build (`error_rate`) is a checkout answering 5xx with code `bad_release`, and Docker refuses the `deployment` box. In both engines a canary runs `ceil(weight x replicas)` extra pods while a weight is held, and blue_green runs a full second (idle) set from the trigger until promotion or abort.
- **Model-only** technologies (Aurora, Spanner, Cassandra LWT, Aerospike, Pulsar, RocketMQ, Dragonfly, ...) have no real implementation.
- **Kubernetes limits.** Verified on a kind cluster: Postgres designs, Valkey/RabbitMQ/Kafka/NATS/SQS async designs (stock seeding and worker reset work; a second run starts clean), PgBouncer, the Debezium CDC relay (stopped and restarted by scaling its Deployment), `order_saga`, Traefik and Envoy gateways, Argo canary and blue_green, KEDA, CNPG failover and Chaos Mesh. Killing the NATS, ElasticMQ or Valkey pod, between runs and mid-run, was verified on kind (the run completes; in-memory data is lost, see the Kubernetes target section). Istio ambient was verified on the `full` profile in an 8 GB, 8-CPU Docker VM (presets 13 and 17; the stack is CPU-bound under load there). Not verified or missing: the other Docker-only technologies. ProxySQL is not built for Kubernetes: it sits in front of a MySQL-wire store, and MySQL itself has no Kubernetes renderer (`render_mysql.go` refuses it), no `kubeStackDeps` MySQL connection (the k8s run is Postgres-only) and no MySQL gauges or migrations there, so ProxySQL needs all of that first, far beyond a small change. Kafka's readiness check on Kubernetes is the open port, because its JVM health script outlasts the probe timeout. `doctor` and `up` refuse designs whose CPU requests the schedulable nodes cannot fit. `make k8s-it` refuses to run when automated: run it from your own terminal.
- **Visual baselines** are per platform and not in CI.
- Admin endpoints of the real stack (`/admin/*`, Toxiproxy, Grafana) have no authentication by design; they bind to random loopback ports only.

---

## 9. Glossary

| Term               | Meaning                                                                                     |
| ------------------ | ------------------------------------------------------------------------------------------- |
| Simulation (sim)   | A world with its own boxes and checks, for example FlashSale.                               |
| Smart box          | One component on the diagram (postgres, queue, cache...).                                   |
| Design             | Boxes plus links plus box settings.                                                         |
| Scenario           | Stock, buyers, arrival pattern, faults.                                                     |
| Preset             | A ready-made design (17 for FlashSale) that shows one mechanism.                            |
| Run                | One execution of design plus scenario plus seed in one mode.                                |
| Exact engine       | Every request is an event. Precise.                                                         |
| Flow engine        | Fluid approximation for giant scale. Estimated.                                             |
| Real mode          | Same design on real containers via the CLI.                                                 |
| Seed               | A 16-hex-char string that fixes all randomness.                                             |
| Profile            | Calibration numbers (service times, capacities). Defaults are in `profiles/published.json`. |
| Calibration        | Measuring a real stack to improve the model's numbers.                                      |
| Golden             | A frozen expected hash that proves determinism across platforms.                            |
| Conformance vector | A preset, a patch and expected check results, shared by model and real services.            |
| xval               | Cross-validation between flow and exact engines.                                            |
| `result_hash`      | Hash of the event trace of a run.                                                           |
| `output_hash`      | Hash of all emitted metric buckets plus the summary.                                        |
| Engine version     | The workspace `version` in root `Cargo.toml`; names the engine asset path.                  |
| wasm / WASI        | WebAssembly builds of the engine: browser (wasm-bindgen) and CLI (wazero).                  |
| Compose            | Docker Compose, the Docker target for real mode.                                            |
| kind               | "Kubernetes in Docker", the local cluster for `--target k8s`.                               |
| Oversold           | More units sold than stock. The headline FlashSale failure.                                 |
| Undersold          | "Sold out" shown while stock was still available.                                           |
| Idempotency key    | A key so a repeated purchase is counted once.                                               |
| Outbox             | A pattern where events are written to the DB then relayed to a queue.                       |
| HPA / KEDA         | Kubernetes autoscalers (modelled and real).                                                 |
| Own instance       | Your own local Postgres or MySQL used instead of a container (`--postgres`, `--mysql`).     |
