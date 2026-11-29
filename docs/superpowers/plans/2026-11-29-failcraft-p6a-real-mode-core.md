# Failcraft P6a: Real Mode Core on Docker (Go) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make real mode work end to end on Docker for presets 1–4:

- `failcraft up flashsale --design 1` starts only the containers the design needs.
- `failcraft run` sends the model's own buyers (same seed) through real nginx, Go checkout replicas, real Postgres and fakepay.
- The same Rust checks, run through wazero, grade the real result.
- A local copy of the web UI shows the run live.

Automated tests prove the key effects on a 16 GB laptop: #1 oversells, #2 stops scaling, #3 storms retries, #4 never oversells.

**Architecture:**

- **Rust.**
  - P2a provides two seams (P2a dependencies PD1–PD3, below): `buyer_schedule()`, the design-independent buyers the exact model itself uses, and `checks::evaluate()`, the six check definitions over target-neutral facts, with an `estimate` flag.
  - The flashsale sim crate gains `real.rs` (P6a): `schedule()` turns PD1 into the wire `BuyerSchedule`, and `real_summary()` maps the request ledger, the final DB state and the payments onto PD2's facts.
  - A new `engine/wasi` crate builds the shared registry for `wasm32-wasip1` as a command module. Commands: `info | validate | run | schedule | real-summary`. Input is JSON on stdin; output is JSON on stdout.
- **Go workspace** (`go.work`):
  - `cli/` builds the `failcraft` binary (Cobra). It embeds the WASI engine, the preset and scenario data, and the web static export.
  - `services/` builds `checkout` and `fakepay` into one distroless image.
- **Commands:**
  - **`up`:** design → target-neutral `stack.Service` specs → generated Compose JSON → `docker compose up --wait` → migrations.
  - **`run`:** schedule (wazero) → reset → open-model generator, per-bucket collector and faults → settle → snapshot → `real-summary` (wazero) → run file.
  - **`ui`:** serves the embedded UI and an API on `127.0.0.1`. The API is REST plus SSE, and SSE carries the same `RunUpdate` JSON as the browser worker.

**Tech stack:**

| Area | Tools |
| --- | --- |
| Go | Go 1.26 (installed: 1.26.7) · Cobra · wazero · pgx v5 · failsafe-go · hdrhistogram-go · OpenTelemetry Go (+ otelhttp, otelpgx) · golangci-lint v2 |
| Go, tests and tools only | testcontainers-go (postgres module) · go-containerregistry (only in `cmd/pin-images`) |
| Rust | existing toolchain 1.99.1, plus the target `wasm32-wasip1` |
| Containers | Docker + Compose ≥ 2.23.1 (installed: 29.8.2 / v5.5.0) · `postgres:18` · `nginxinc/nginx-unprivileged:1.30-alpine` · `ghcr.io/shopify/toxiproxy` 2.x · `grafana/otel-lgtm` (optional) · `gcr.io/distroless/static-debian12:nonroot` and `golang:1.26-alpine` (to build the services image) |
| Web | the existing Next.js export, Vitest and Playwright |

- **Library versions:** the latest stable release at execution time (spec §16), recorded in `go.mod`.
- **Image tags:** listed in `cli/internal/images/images.json` and pinned by digest with `cmd/pin-images`.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §6.3, §7.3, §7.5, §7.7, §8.1, §8.5, §8.7, §8.8 and §8.9 (definition of done), plus §10.

**Related plans:** [roadmap](2026-11-29-failcraft-roadmap.md), the [P2a architecture brief](2026-11-29-failcraft-p2a-architecture-brief.md) (the model contract) and the reconciled [P2a plan](2026-11-29-failcraft-p2a-flashsale-core.md), which is authoritative for every FlashSale name this plan uses.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Leave all changes in the working tree.
- **Licence:** Apache-2.0. Every dependency, Go modules included, must be OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0).
- **Images:**
  - "Default container images must have OSI-approved licences. Source-available images are opt-in profiles only. Never use Bitnami images … or LocalStack" (§5).
  - "Images are pinned by digest" (§8.7, §10).
- **Only boxes in the design are started** (§8.7). The two infrastructure sidecars are Toxiproxy (always) and otel-lgtm (only with `--observability`).
- **User machines:** "The only hard requirement is Docker" (§5). That means macOS on Apple Silicon with 16–32 GB, Linux, and Windows through WSL2 (§5, §7.7).
- **No accounts, no telemetry from the CLI** (§5, §10).
- **Determinism:** "the same design, scenario, seed and engine version must give identical results in every browser and in the CLI" (§5). So the WASI build must reproduce every golden.
- **Local API** (§8.7):
  - It listens on `127.0.0.1` at a random port.
  - "a per-session secret token in the URL, then a cookie"
  - "Host and Origin header checks (protects against DNS rebinding)"
  - "no permissive CORS"
  - "CSRF protection on state-changing calls"
- **Traffic generator** (§8.7):
  - It sends the same buyers as the model: the schedule comes from the engine through wazero, with the same seed.
  - It uses open-model scheduling and measures latency from the *intended* send time.
  - It records HDR histograms and a per-request ledger.
  - It runs outside the containers.
  - "Fails the run if it can't keep up with the schedule; it never silently drops requests."
- **Checks:**
  - "The same Rust correctness checks run through wazero" (§8.7).
  - In real mode, undersold is "estimated as min(units unsold at end, sold-out rejections) and labelled as an estimate" (§7.5).
- **Labelling:** every real number is labelled *measured (real)* (§4), and run files carry `mode: "real"`.
- **P1 contracts:**
  - Rust types in `schema/` are the wire source of truth (`make schema`, `make schema-check`).
  - Seeds are 16-char lowercase hex strings. Times are integer nanoseconds.
  - Metric IDs look like `name{k="v",...}`, with labels sorted by key.
  - `u64` JSON values stay at or below 2^53 − 1.
  - `protocol.ts` is append-only.
  - A changed golden hash requires an engine-version bump (CONTRIBUTING). No P6a task changes a golden; if one would, it stops and reports, because the version names `/engine/<version>/` for every lane (ruling P6a-27).
- **Commands:**
  - Run JS commands, and every `make` target that calls pnpm, with `PATH=/opt/homebrew/bin:$PATH` (Node 26). After Task 4, `make cli` and `make e2e-real` call pnpm (through `cli-web`).
  - Go code is written test-first and tested with `go test -race`. `make go-lint` (golangci-lint) must stay clean.
  - An RTK shell hook may rewrite a plain `pnpm lint`; use `make` targets or `rtk bypass pnpm lint`.
- **Concurrency** (lanes run in one working tree):
  - P2a owns `schema/`, `engine/`, `sims/flashsale/model/` and `testdata/flashsale/` until its Task 14 is done. P4, then P3a, own `apps/web/`. A P6a task touches those paths only in the wave "Execution order" gives it.
  - Shared root files (`Makefile`, `.gitignore`, `biome.json`, `Cargo.toml`, `rust-toolchain.toml`, `go.work`, `CONTRIBUTING.md`, `README.md`, `.github/workflows/ci.yml`): re-read right before editing, make minimal targeted edits, never rewrite the whole file. `Cargo.lock` changes only through cargo.
- **Formatting:** `cargo fmt -p <each crate you touched>`; hand-written JSON under `testdata/` and every TS file: `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your paths>` (`make ci` runs `biome check .`); Go: the golangci-lint formatters. Biome ignores `cli/` and `services/` (Task 1), whose JSON is Go-generated.
- **Security:** the local API and all file, process and database code follow the installed `code-security` skill (`~/.claude/skills/code-security/rules/`: `command-injection`, `sql-injection`, `path-traversal`, `csrf`, `secrets`, `docker`, `race-condition`, `ssrf`). In practice:
  - Run processes with an argv list, never through a shell.
  - Use parameterized SQL only.
  - Open run files through `os.Root`.
  - Generate secrets and store them in 0600 files.
  - Run containers as non-root and drop capabilities.

## Review Focus

These are the inputs and conditions most likely to hurt a real user that no feature test would naturally cover. Each one has a pinned test in the owning task.

1. **A hostile web page, or a DNS-rebinding attack, reaching the local API.** The API controls Docker. A wrong `Host`, a cross-site POST, a missing or forged CSRF header, or a missing cookie must each be rejected. No response may ever carry `Access-Control-Allow-Origin`. Tests in Task 14.
2. **The laptop can't keep up, or a service stalls.** The generator must keep sending on schedule (no coordinated omission), measure latency from the intended time, and fail the run loudly, never silently dropping a request. Tests in Task 11.
3. **A second run on the same stack.** It must start from the same state: stock, orders, idempotency keys, service counters and the fakepay store. Otherwise idempotent replays from run 1 corrupt run 2's checks. Test in Task 12.
4. **Docker in an odd state:** the CLI missing, the daemon stopped, Compose too old, the services image not built, or too little memory. Each must give one clear line with a fix, exit code 2, and nothing started. Tests in Task 9.
5. **Interrupted commands** (Ctrl-C during `run`, a killed CLI). The run lock must be released, injected faults reverted, no half-written run file left, and `down` must still work without the state file. Tests in Tasks 10, 12 and 13.

Two further cases are also pinned:

- The load balancer must never retry a POST on another replica, because that would create purchases the model never makes. Test in Task 8.
- Run IDs coming from the CLI or the API must never escape the runs directory. Tests in Tasks 12 and 14.

---

## Scope: P6a, P6b, P6c

| Plan | Contents | Waits for |
| --- | --- | --- |
| **P6a (this plan)** | <ul><li>Docker target end to end for presets 1–4: `up`, `run`, `ui`, `down [--purge]`, `prune`, `doctor`, `list`, `export`</li><li>WASI engine with wazero: schedule, checks, goldens</li><li>`checkout`: strategies 1–4, isolation levels, idempotency, per-user limit, payment and restore</li><li>`fakepay`: synchronous, Stripe-style idempotent API; latency, decline, 5xx and unknown-outcome knobs</li><li>Generator and ledger; real checks</li><li>Toxiproxy and Docker faults from a fault list</li><li>Hardened local API, embedded UI, minimal `/lab/real/` page</li><li>Optional otel-lgtm profile</li><li>Definition-of-done tests</li></ul> | P1 (done), P2a |
| **P6b** | <ul><li>Own-instance target: `--postgres DSN`, localhost or private addresses only, dedicated `failcraft_flashsale` schema, confirmation, `--purge` drops it</li><li>Calibration hooks for P7: micro-benchmark entry points and environment capture into a profile</li><li>fakepay async semantics: webhooks (duplicated, out of order, delayed), authorise vs capture, pending and late authorisation, status queries</li><li>Fault timeline read from `Scenario.faults`</li><li>Publishing `failcraft-services` to GHCR, pinned by digest (or in P11)</li></ul> | P6a; P2b for fakepay async; P2c for `Scenario.faults` |
| **P6c (proposed)** | Real mode for presets 5–10: worker, outbox relay, reservation expiry, reconciler, waiting room, lottery; Valkey, the default queue, PgBouncer | P2b, P2c |

Also not in P6a, on purpose:

- **Live domain events.** `RunUpdate` has no event variant, and the worker protocol reserves `frames` for P3. Real runs stream metrics live and deliver witness events with `done`, exactly like the browser engine.
- **Raw HDR histograms in run files.** Run files hold the bucket `HistSummary`s plus the overall latency summary in `ledger_summary`, the same shape modelled runs use.
- **Calibration profile reference** in run files (P7). **Predicted vs measured** (P7). **Distribution and supply chain:** GoReleaser, Homebrew, install script, cosign, Renovate, CodeQL (P11). `go install` works from a clone after `make cli-assets`, because the embedded assets are generated.
- **Checkout's "state snapshot" admin endpoint** (§8.8). Checkout keeps its state in Postgres, which the CLI reads directly (`flashsale.Snapshot`). fakepay, which keeps its state in memory, has `/admin/snapshot`.

## Planner decisions

- **D1. Compose: generate a JSON file and shell out to `docker compose`.** compose-go only loads and validates Compose files. To run one, we would need either:
  - the Compose v5 SDK, which brings moby, buildkit and containerd into the binary and changes often; or
  - our own reimplementation of networks, volumes, ordering on `depends_on: service_healthy`, and health gating on the Engine API.

  Shelling out has these advantages:
  - It adds zero dependencies and uses the Compose every Docker install already ships (Desktop, OrbStack, Rancher, Colima with the plugin, Linux).
  - `up --wait` gives health gating, and `ps --format json` is machine-readable.
  - It works on the same project from `pause`, `kill` and `start` (the fault path) and from `down -p` (works without the file).
  - Integration tests exercise exactly what users run.

  We write the file with `encoding/json`: JSON is valid YAML, so no YAML dependency is needed. The minimum Compose version is 2.23.1, for inline `configs.content`, so we never bind-mount host files. Preflight enforces it.
- **D2. WASI ABI: a command module.** `argv[1]` names the command, stdin carries the JSON input, and stdout the JSON output. Errors go to stderr with exit code 1. The module is compiled once per process, and each call creates one anonymous instance. It gets no filesystem, clock or randomness, so it stays deterministic.
- **D3. Service metrics come from each service's drain endpoint and from DB polling, not from Prometheus** (a deviation from §8.7). Prometheus lives in otel-lgtm, which is optional on a 16 GB laptop, and a 15 s scrape is too coarse for 100 ms buckets. The metric IDs are the shared ones. A Prometheus path can come with P7 if it is needed.
- **D4. Service specs are typed Go** in `cli/internal/stack` (the type) and `cli/internal/flashsale` (the mapping per box kind), not data files in `sims/flashsale/real/` (a deviation from §8.2). Go embedding cannot reach outside its module, and typed values need no loader. The specs remain target-neutral, so P8 adds a Helm renderer over the same `[]stack.Service`.
- **D5. Toxiproxy always sits on the checkout→stock-store and checkout→payment paths.** Faults can then be injected without restarting anything. Until P2c adds `Scenario.faults`, faults come in a list outside the `RunRequest` (`run --faults file.json`, or `faults` in the API body).
- **D6. Every published port is `127.0.0.1::<container port>`:** bound to loopback, with an ephemeral host port. Endpoints are discovered with `compose ps`. Port conflicts are then impossible, so preflight checks only an explicit `--ui-port`.
- **D7. The project's own image, `failcraft-services`, is built locally** with `make services-image` (tag `failcraft-services:dev`, `pull_policy: never`) until P11 publishes and pins it. Third-party images are always digest-pinned.
- **D8. CLI state:**
  - Location: `os.UserConfigDir()/failcraft` (override with `FAILCRAFT_HOME`).
  - Layout: `stacks/<sim>/{stack.json,compose.json}` and `runs/<id>/{run.json.gz,ledger.jsonl.gz}`.
  - Permissions: directories 0700, files 0600.
  - Passwords are random per stack and reused while the stack's volume exists.
- **D9. Real-mode limits:**

  | Limit | Value |
  | --- | --- |
  | Buyers per run | ≤ 200,000 |
  | Default `--max-lag` | 50 ms |
  | Client timeout | the scenario's `buyers.timeout_ms` (P2a D3), carried as `BuyerSchedule.timeout_ns` |
  | Settle wait | ≤ 30 s |
  | Default seed | `000000000000002a` |
  | Default `duration_ms` | 10,000 |
  | Default `bucket_ms` | 100 |
- **D10. The CLI owns the database migrations** (`cli/internal/flashsale/migrations/`). It applies them after `compose up`. The P6b own-instance target and the P8 Kubernetes target reuse them.
- **D11. Exit codes:**

  | Code | Meaning |
  | --- | --- |
  | 0 | Success |
  | 1 | Error |
  | 2 | Preflight refused, or confirmation needed |
  | 3 | The run failed: the generator fell behind or overloaded |

  A failing correctness check is a result, not an error, so it still exits 0.
- **D12. fakepay draws each request's outcome from a PRNG seeded by `(run seed, FNV-1a(idempotency key))`.** The same key always gets the same outcome, whatever the arrival order, which makes the conformance vectors deterministic.

## Assumed contracts — reconciled on 2026-11-30

Each row was checked against the reconciled P2a plan (rulings P2a-1…25 in its ledger) and the landed code: `schema/src/{lib.rs,run.rs,dist.rs,flashsale/}`, `engine/core/src/{engine.rs,metrics.rs,hash.rs,rng.rs,dist.rs}`, `engine/registry`, `engine/wasm/src/lib.rs`, `testdata/goldens/`, `Makefile`, `biome.json`, `ci.yml`, `CONTRIBUTING.md`, `packages/engine-client/src/{protocol.ts,client.ts}` and `apps/web/app/lab/`. Every task below already uses the reconciled names. The rulings (P6a-5 onward) are in the ledger.

| # | Assumption (as planned) | Outcome | Used by |
| --- | --- | --- | --- |
| A1 | P2a schema shapes as in the brief | **Holds, with corrections** (landed in P2a Task 1): see "Schema facts" below. | 2, 3, 6–8, 12, 17 |
| A2 | Presets `testdata/flashsale/presets/0N-<slug>.json`; default scenario `alibaba-2012-mini.json` | **Holds.** P2a Task 12 writes `01-naive-rmw`, `02-select-for-update`, `03-optimistic-retry`, `04-conditional-update` and `scenarios/{alibaba-2012-mini,undersell-demo}.json`. The design ID is the file stem (the content-contract id, P2a-11). `--design` accepts `1`–`4`, the id, the slug after `NN-` (`naive-rmw`) or a file path (id `custom`). | 8, 10, 12, 17 |
| A3 | `buyer_schedule(&FlashSaleParams, Seed) -> BuyerSchedule` exists | **Does not exist: P2a dependency PD1** (P2a Task 9), `buyer_schedule(&Scenario, Seed) -> Vec<PlannedBuyer>`. Rank is by `(send_ns, buyer)` (P2a D2), not `arrive_ns`. Retry backoffs are P2a's `backoff_ns` (full jitter = `next_u64() % (bound_ns + 1)`). Task 2 wraps PD1 into the wire `BuyerSchedule`. | 2, 3, 4, 11, 12 |
| A4 | `checks::evaluate(&Facts, CheckMode) -> ChecksOutput`, type `CheckResult` | **Does not exist: PD2** (P2a Task 10), `checks::evaluate(&CheckFacts) -> Vec<Check>`. The type is `Check { id: CheckId, status: CheckStatus, value: f64, witnesses: Vec<Vec<u64>> }`. `Undersold::{Exact, Estimate}` replaces `CheckMode`. `DomainEvent { id, t_ns, box, buyer, attempt, kind }` with `kind` tagged `type` has landed. Task 3 maps real data onto `CheckFacts`. | 3 |
| A5 | `CheckResult` gains `estimate: bool` | **PD3** (P2a Task 10, with PD2): `Check.estimate`, `#[serde(default, skip_serializing_if = "is_false")]`, so model output and hashes are unchanged. An estimated check is `warn` when > 0 and never `fail` (ruling P6a-15). | 3, 15 |
| A6 | Metric vocabulary | **Corrected** to P2a Task 11's table: the outcome is `limit_exceeded` (not `limit`), and the `errors_total` codes are exactly `40001`, `timeout`, `too_many_clients` and `unique_violation` (no `conflict`). See "Metric IDs" below. | 7, 11, 12, 15, 17 |
| A7 | Checkout timing and buyer behaviour | **Corrected** to P2a D2–D9. See "Checkout and buyer behaviour" below. | 6, 7, 8, 11 |
| A8 | Conformance file `{cases:[{name, preset, scenario, overrides?, expect:[{check, op, value}]}]}` | **Different** (P2a Task 12): `{"version":1,"seed","duration_ms","scenario","cases":[{"name","preset","patch","scenario"?,"seed"?,"duration_ms"?,"expect":{"checks":{"<check id>":"<status>"},"counters_gt0"?:["<metric id>"],"lost_update_witnesses"?:true}}]}`. Paths are relative to `testdata/`, and `patch` maps JSON pointers to values on the design. Task 17 reads this format. | 17 |
| A9 | Registry keeps `ENGINE_VERSION`, `sims()`, `create_runner()`; P2a registers flashsale | **Holds.** After P2a Task 0, `type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>`, and `create_runner` parses, then calls `EngineOptions::from_request`, then looks up the sim. P2a Task 13 adds the flashsale row. `engine/wasm` builds `EngineInfo` inline today; Task 4 moves it into `failcraft_registry::engine_info()`. | 4 |
| A10 | No `RunFile` in `schema/` | **Holds** (none in `schema/`, and P3a defines none). Task 3 adds `schema/src/run_file.rs`. | 3, 12, 14 |
| A11 | P2c fault shape `{at_ms, role, kind, duration_ms?, latency_ms?, jitter_ms?}`, aimed at roles | **Holds, as a P6a-local Go type.** P2c is not planned yet, and P2a's `Scenario` has no `faults`. Roles use P2a's `Role` names (`stock_store`, `payment_provider`). P6b switches to `Scenario.faults`. | 13 |
| A12 | Go module paths from the origin remote | **Holds:** origin is `git@github-personal:chinmay29hub/failcraft.git`, so `github.com/chinmay29hub/failcraft/cli` and `…/services` (ruling P6a-4). | 1, 5 |

Details:

- **Schema facts (A1).** Landed in `schema/src/flashsale/{design,scenario,output}.rs` and re-exported at the crate root:
  - `FlashSaleParams { design: Design, scenario: Scenario }`. Every input type is `deny_unknown_fields`. Box and SKU ids are `Ident` (`^[a-z][a-z0-9-]{0,31}$`).
  - `Design { boxes: Vec<BoxSpec>, links: Vec<Link> }`, with `BoxSpec { id, #[serde(flatten)] config: BoxConfig }`. `BoxConfig` is tagged `kind`:
    - `buyers {}`
    - `load_balancer { algorithm: round_robin | least_conn | p2c }`
    - `checkout { replicas, threads_per_replica, pool_size, app_time: Dist, idempotency, per_user_limit_check: none | naive | unique_constraint, db_timeout_ms, retry: RetryPolicy }`
    - `postgres { isolation: read_committed | repeatable_read | serializable, max_connections, cpu_cores, stmt_time: Dist, commit_time: Dist, strategy: StockStrategy }`
    - `payment { latency: Dist, fail_prob, timeout_ms }`
  - **The stock strategy lives on the postgres box** (`postgres.strategy`), tagged `kind`: `naive_rmw | select_for_update | optimistic{max_retries} | conditional_update`.
  - The payment box has no `error_prob` or `unknown_outcome_prob` (P2b). fakepay's config rendered from a design sets both to 0; tests and `/admin/config` set them.
  - `Link { from, to, role: http | stock_store | payment_provider }`. `RetryPolicy { max_attempts, backoff }`, with `Backoff` tagged `kind`: `none | fixed{ms} | exponential{base_ms, cap_ms} | full_jitter{base_ms, cap_ms}` (u32 ms).
  - `Scenario { skus: [{id, stock, per_user_limit?}], buyers: { count, arrival: spike{window_ms} | uniform{window_ms} | waves{count, window_ms, gap_ms}, double_click_prob, double_click_delay, think_time, retry, timeout_ms }, payment_window_ms }`. `buyers.timeout_ms` is the client request timeout (P2a D3).
  - P2a validation (P2a Task 3) also requires `max_attempts ≥ 1`, and `per_user_limit == 1` on every SKU when `per_user_limit_check = unique_constraint` (P2a-5).
  - Preset box ids and order (P2a D14): `buyers`, `lb`, `checkout`, `pg`, `pay`, at indices 0–4.
- **Metric IDs (A6).** Real mode emits a subset of P2a Task 11's IDs, with identical names, labels and label values. `B`, `C` and `P` are the buyers, checkout and postgres box ids; `s` is a SKU id.
  - `requests_total{box=B,outcome=o}`, o ∈ `ok, sold_out, payment_failed, limit_exceeded, error, timeout`; `latency_ns{box=B}`.
  - `requests_total{box=C,outcome=o}`, o ∈ `ok, sold_out, payment_failed, limit_exceeded, error`; `errors_total{box=C,code=c}`, c ∈ `40001, timeout, too_many_clients, unique_violation`; `retries_total{box=C}` (DB retries plus optimistic re-runs); the gauge `queue_depth{box=C}` (waiters for a thread, summed over replicas); `pool_wait_ns{box=C}` (every acquisition, including 0).
  - `db_connections{box=P}`.
  - `orders_confirmed_total{sku=s}`, `stock_remaining{sku=s}`, `stock_true{sku=s}`, `oversold_units{sku=s}`.
  - The codes `conflict` and `internal` appear only in response bodies and the ledger (ruling P6a-8).
- **Checkout and buyer behaviour (A7),** aligned with P2a D2–D9:
  1. The checkout thread is held for the whole request, payment included (D5).
  2. Exactly one `app_time` per transaction, inside it: strategies 1–3 between the read and the write, `conditional_update` before the UPDATE. Restores: naive, `select_for_update` and optimistic between the read and the write; conditional none. Confirm: none. Nothing sleeps before the connection is taken.
  3. The naive per-user count is the purchase transaction's first statement (D9). A unique-constraint violation is outcome `limit_exceeded` with code `unique_violation`, never retried (D7).
  4. DB errors `40001`, `timeout` and `too_many_clients` re-run a fresh transaction after the checkout backoff, up to `retry.max_attempts` tries in total. An optimistic conflict re-runs a fresh transaction after the checkout backoff, up to `max_retries` times, then gives `error` (D7).
  5. Compensations (confirm, cancel + restore) retry on any error, with the checkout backoff and no attempt cap (D7, P2a-4).
  6. Idempotency stores business outcomes and replays them. An `error` outcome deletes the key, so a retry re-executes. Waiters hold their thread and get the owner's outcome (D8).
  7. A client timeout does not stop server-side work (D3).
  8. Buyers: `send_ns = arrive_ns + think`. The double click is a one-shot extra attempt with the same key at `send_ns + delay`, never retried. `error` and client timeouts retry with the same key after the planned backoff. `ok`, `sold_out`, `limit_exceeded` and `payment_failed` end the buyer. The client timeout is `buyers.timeout_ms`.
  9. Deviations kept on purpose (ruling P6a-13): `db_timeout_ms` is one deadline per attempt over the connection acquire plus the transaction (the model bounds each wait separately), and real mode ignores `payment_window_ms`.

### P2a dependencies (for the controller to inject into the P2a plan)

P6a never edits the P2a plan or P2a's paths while P2a runs. These additions belong in P2a, where they are cheapest to write once and where P2a's goldens already cover them. Each names the P2a task it must land in.

- **PD1 → P2a Task 9 (buyer behaviour): a design-independent buyer schedule that the model itself uses.**

  ```rust
  pub struct PlannedBuyer { pub buyer: u32, pub rank: u32, pub arrive_ns: u64, pub send_ns: u64,
      pub double_click: bool, pub double_click_delay_ns: u64, pub retry_backoff_ns: Vec<u64> }
  pub fn buyer_schedule(scenario: &Scenario, seed: Seed) -> Vec<PlannedBuyer> // buyer-id order; `pub use` from lib.rs
  ```

  - It makes exactly the D1 and D2 draws, through `RngStreams::new(seed.0)` (the streams `ctx.stream` returns): stream `arrivals`, one value per buyer in buyer-id order; then stream `buyer/{i}`: think time, the double-click `unit_f64` (`double_click = u < double_click_prob`), the double-click delay (always drawn), then `backoff_ns(&scenario.buyers.retry.backoff, n, &mut stream)` for n = 1 … `max_attempts − 1`.
  - `send_ns = arrive_ns + think`, and `rank` is the position by `(send_ns, buyer)`.
  - `FlashSale::init` takes its arrivals, ranks, double-click decisions and retry backoffs from it, so there is one copy of the draw code. `arrival_order()` and `buyer_plans()` derive from it. Taking `&Scenario` makes design independence structural.
  - P2a test `buyer_schedule_drives_the_model`: for `scenario(500, 100, 500)` with `double_click_prob` 0.3, `buyer_plans()` equals the `(rank, double_click, double_click_delay_ns)` of `buyer_schedule`, and `arrival_order()` equals its `(send_ns, buyer)` pairs, sorted.
- **PD2 → P2a Task 10 (checks): the six check definitions as pure functions over target-neutral facts.** `build_summary` calls them, and P6a's real path calls the same function (spec §7.5: "The definitions are **shared code**").

  ```rust
  // sims/flashsale/model/src/checks.rs (`pub mod checks;`). No Ev, EvKind, Truth or FlashSale in these types.
  pub struct CheckFacts {
      pub skus: Vec<SkuFacts>,          // by SKU index (scenario order)
      pub orders: Vec<OrderFacts>,      // committed orders, in order-id order (uncommitted/aborted orders are not facts)
      pub ranks: Vec<u32>,              // rank per buyer id
      pub lost_updates: Vec<Vec<u64>>,  // oversold witnesses (event ids)
      pub undersold: Undersold,
      pub orphan_captures: Vec<u64>,    // capture event ids whose order does not exist (the model passes [])
  }
  pub struct SkuFacts { pub initial: u64, pub per_user_limit: Option<u32> }
  pub struct OrderFacts { pub buyer: u32, pub key: u32, pub sku: u16, pub status: OrderState, pub needs_payment: bool,
      pub created: u64, pub captures: u32, pub first_capture: Option<u64> }   // created/first_capture: event ids
  pub enum OrderState { Pending, Confirmed, Cancelled }
  pub enum Undersold { Exact { count: u64, witnesses: Vec<Vec<u64>> }, Estimate(u64) }
  pub fn evaluate(f: &CheckFacts) -> Vec<Check>
  ```

  - The rules are exactly D11, D12 and Task 10's (`CheckId` order, `WITNESS_CAP` per list, witnesses only on `fail` or `warn`), plus two:
    - each `orphan_captures` id is one `payment_order_match` mismatch, with witness `[capture]`;
    - `Undersold::Estimate(v)` gives value v, `estimate: true`, status `warn` if v > 0 else `pass`, and no witnesses.
  - `build_summary` maps the model state onto `CheckFacts`, calls `evaluate`, then builds `witness_events` from the referenced ids.
  - P2a test `evaluate_estimate_warns`: `Undersold::Estimate(2)` gives `warn`, 2.0, `estimate` true and no witnesses; `Estimate(0)` gives `pass`; one orphan capture gives `payment_order_match` fail 1 with witness `[id]`.
- **PD3 → P2a Task 10, with PD2: the `estimate` flag.** `Check` gains `#[serde(default, skip_serializing_if = "is_false")] pub estimate: bool` in `schema/src/flashsale/output.rs` (with `fn is_false(b: &bool) -> bool`). The model always sets `false`, so model JSON and every golden hash stay unchanged. Task 10 adds `estimate: false` to the literal in the schema test `check_shape`, then runs `PATH=/opt/homebrew/bin:$PATH make schema` (TypeScript gets `estimate?: boolean`).
- **Fallback.** If a PD has not landed when the P6a task that needs it starts (Task 2 for PD1, Task 3 for PD2 and PD3), that task's Step 0 makes the same change in the P2a crate. P2a is complete by then, so no lane conflicts. The change must be golden-neutral: if `cargo test --locked -p failcraft-registry --test golden` fails, stop and report under "Rulings needed", because a version bump is a cross-lane decision (ruling P6a-27).

## Execution order

P2a runs in parallel and owns `schema/`, `engine/`, `sims/flashsale/model/` and `testdata/flashsale/` until its Task 14 is done. P4, then P3a, own `apps/web/`. Each P6a task therefore belongs to a wave:

| Wave | Tasks (in order) | Starts when |
| --- | --- | --- |
| A — **now** | 1 → 5 → 6 → 7 | At once. Go only; Tasks 6–7 read only P2a's landed schema shapes. |
| B | 8 → 9 → 10 | Task 7 is done and P2a Task 12 is done (preset, scenario and conformance files). |
| C | 2 → 3 | P2a Task 14 is done (P2a complete, with PD1 from P2a Task 9 and PD2 + PD3 from P2a Task 10). |
| D | 4 → 11 → 12 → 13 → 14 → 16 | Task 3 and Task 10 are done. |
| E | 15 | P4 is complete in `apps/web`, and no P3a task is editing `apps/web` or `packages/engine-client`. It needs only Task 14's documented API shapes, so it may start before Task 14. |
| F | 17 | Tasks 15 and 16 are done. |

- **Parallel:** wave C runs beside wave B (disjoint files; cargo and schema commands against Go commands). Task 15 runs beside wave D (TypeScript against Go).
- **Not parallel, although the files are disjoint:**
  - Task 4 beside wave B: Task 4 makes `go-test` build the WASI engine and adds `cli/internal/engine`, so wave B's `make go-test` would compile a package that is mid-TDD.
  - Two tasks in the same Go module: `make go-test` and `make go-lint` cover whole modules, and every task has a RED phase.
  - Tasks 2–4 beside any other lane's command that builds the Rust workspace or the wasm engine (P3a's `make engine-assets`/`make e2e`, the controller's `make ci`): they edit `schema/`, `sims/flashsale/model/` and `engine/`, which those commands compile.
  - Anything beside Task 17, which builds the binary and runs every suite.
- `make ci` gains `go-lint` and `go-test` only in Task 17 (ruling P6a-19), so other lanes' `make ci` runs never compile P6a code that is mid-TDD.

## File map

```
go.work  .golangci.yml                       # new; Makefile, .gitignore, biome.json, Cargo.toml, rust-toolchain.toml, ci.yml modified
cli/      go.mod
  cmd/failcraft/      main.go app.go up.go run.go ui.go down.go prune.go doctor.go list.go export.go browser.go (+ tests)
  cmd/pin-images/     main.go
  internal/assets/    assets.go  dist/README.md            (dist/* generated by make cli-assets)
  internal/engine/    engine.go types.go                   (wazero runner + Go mirrors of schema types)
  internal/images/    images.json images.go
  internal/stack/     service.go compose.go state.go
  internal/flashsale/ design.go render.go nginx.go db.go migrations/001_init.sql testdata/
  internal/docker/    docker.go
  internal/preflight/ preflight.go
  internal/loadgen/   loadgen.go classify.go
  internal/run/       run.go collector.go metrics.go runfile.go
  internal/faults/    faults.go toxiproxy.go
  internal/server/    server.go auth.go hub.go
  e2e/                dod_test.go helpers_test.go
services/ go.mod Dockerfile .dockerignore
  cmd/checkout/main.go  cmd/fakepay/main.go
  internal/svc/       http.go metrics.go metricid.go otel.go
  internal/dist/      dist.go
  internal/fakepay/   fakepay.go store.go
  internal/checkout/  config.go store.go strategy.go errors.go server.go idempotency.go payment.go
  internal/testpg/    testpg.go
engine/wasi/          Cargo.toml src/main.rs           # new crate failcraft-engine-wasi
engine/registry/src/lib.rs  engine/wasm/src/lib.rs     # modified
schema/src/flashsale/real.rs  schema/src/run_file.rs   # new (+ flashsale/mod.rs, lib.rs, bin/export_schemas.rs)
sims/flashsale/model/src/real.rs  tests/{schedule.rs,real.rs}   # new files in the P2a crate (after P2a Task 14)
packages/schema-ts/scripts/gen.mjs  src/index.ts       # + run-file (Task 3)
packages/engine-client/src/real-client.ts  test/real-client.test.ts
apps/web/app/lab/real/page.tsx  apps/web/e2e/real.spec.ts
testdata/real/{real-run-input.json,checkout-config.json,fakepay-config.json}
testdata/conformance/{fakepay.json,checkout.json}
```

Every `_test.go` file sits next to the code it tests. Integration tests are tagged `//go:build integration` and the definition-of-done suite `//go:build e2e`. Both need Docker running; OrbStack works.

---

### Task 1: Go workspace, CLI skeleton, image pins, lint wiring

**Wave A — starts now** (no P2a dependency).

**Files:**
- Create: `go.work`, `.golangci.yml`, `cli/go.mod`, `cli/cmd/failcraft/main.go`, `cli/cmd/failcraft/app.go`, `cli/cmd/failcraft/main_test.go`, `cli/internal/images/images.json`, `cli/internal/images/images.go`, `cli/internal/images/images_test.go`, `cli/cmd/pin-images/main.go`
- Modify (shared root files: re-read, minimal edits): `Makefile`, `.gitignore`, `biome.json`

**Interfaces:**
- Produces:
  - `go.work`: `go 1.26`, `use ./cli` (Task 5 adds `./services`).
  - Module `github.com/chinmay29hub/failcraft/cli`, `go 1.26`.
  - `cmd/failcraft`:
    - `var version = "dev"`, overridden with `-ldflags "-X main.version=…"`.
    - `type app struct { in io.Reader; out, errOut io.Writer; interactive bool }`. Later tasks add fields.
    - `func newApp() *app`: `interactive` is true when `os.Stdin` is a character device.
    - `func newRootCmd(a *app) *cobra.Command`: `Use: "failcraft"`, `Version: version`, `SilenceUsage: true`, `SilenceErrors: true`.
    - `type exitError struct { code int; err error }`, with `Error()` and `Unwrap()`.
    - `func exitCode(err error) int`: nil → 0, `exitError` → its code, otherwise 1.
    - `func run(args []string, a *app) int`: prints the error to `errOut` and returns `exitCode`. `main` calls `os.Exit(run(os.Args[1:], newApp()))`.
  - `internal/images`:
    - `type Image struct { Tag string; Ref string; DevRef string; License string; Sizes map[string]int64; BuildOnly bool }`. JSON keys: `tag`, `ref`, `dev_ref`, `license`, `sizes`, `build_only`.
    - `type Table map[string]Image`
    - `func Load() (Table, error)`: reads the embedded `images.json`.
    - `func (t Table) Resolve(name string) (ref string, dev bool, err error)`: returns `Ref`, or `DevRef` when `Ref == ""`.
    - `func (t Table) DownloadBytes(name, platform string) (int64, bool)`
  - Entries in `images.json`:

    | Name | `tag` | Licence |
    | --- | --- | --- |
    | `postgres` | `docker.io/library/postgres:18` | `PostgreSQL` |
    | `nginx` | `docker.io/nginxinc/nginx-unprivileged:1.30-alpine` | `BSD-2-Clause` |
    | `toxiproxy` | `ghcr.io/shopify/toxiproxy:<latest 2.x>` | `MIT` |
    | `otel-lgtm` | `docker.io/grafana/otel-lgtm:<latest>` | `Apache-2.0 AND AGPL-3.0-only` |
    | `golang` | `docker.io/library/golang:1.26-alpine` | `BSD-3-Clause` |
    | `distroless-static` | `gcr.io/distroless/static-debian12:nonroot` | `Apache-2.0` |
    | `failcraft-services` | `""` | `Apache-2.0` |

    - `golang` and `distroless-static` have `build_only: true`.
    - `failcraft-services` has `ref: ""` and `dev_ref: "failcraft-services:dev"`.
  - `cmd/pin-images`: `go run ./cmd/pin-images [-only name]`. For every entry with a `tag`, it resolves the tag to its index digest and writes `ref = tag + "@" + digest`. For `linux/amd64` and `linux/arm64` it writes `sizes[platform]` = the sum of the layer sizes plus the config size. Use go-containerregistry `remote.Index` / `remote.Image`. It rewrites `images.json` with sorted keys, 2-space indentation and a final newline.
  - Makefile targets (each also added to `.PHONY`):

    | Target | Does |
    | --- | --- |
    | `cli` | `cd cli && go build -trimpath -ldflags "-X main.version=$(VERSION)" -o ../bin/failcraft ./cmd/failcraft`; `VERSION ?= dev` |
    | `go-test` | `for m in $(GO_MODULES); do (cd $$m && go test -race ./...) \|\| exit 1; done`, with `GO_MODULES := cli` |
    | `go-lint` | the same loop with `golangci-lint run ./...` |

    - `ci` does **not** gain `go-lint` and `go-test` yet: Task 17 adds them together with the CI job's Go setup (ruling P6a-19).
    - `setup` gains `go install github.com/golangci/golangci-lint/v2/cmd/golangci-lint@<pinned v2.x>`.
  - `.gitignore` adds `bin/`.
  - `biome.json` `files.includes` gains `"!cli"` and `"!services"`: their JSON (`images.json`, the Compose golden, `measured-ram.json`) is written by Go, and `make ci`'s `biome check .` would reject `MarshalIndent` arrays (ruling P6a-20).
  - `.golangci.yml`: `version: "2"`, enabling the defaults plus `bodyclose`, `errorlint`, `gosec`, `noctx` and `misspell`; formatters `gofmt` and `goimports`. It is found from `cli/` and `services/` by the parent-directory search.

- [ ] **Step 1: Write failing tests**

```go
// cli/internal/images/images_test.go
func TestEveryImageIsPinnedOrDevOnly(t *testing.T) // each entry: Ref == Tag+"@sha256:"+64 lowercase hex, or (Tag == "" && Ref == "" && DevRef != "")
func TestNoForbiddenImages(t *testing.T)          // no Tag/Ref/DevRef contains "bitnami/" or "localstack/"
func TestLicencesAreOSI(t *testing.T)            // every " AND "-part of License ∈ {PostgreSQL, BSD-2-Clause, BSD-3-Clause, MIT, Apache-2.0, AGPL-3.0-only, MPL-2.0, ISC}
func TestPinnedImagesHaveBothPlatforms(t *testing.T) // Ref != "" ⇒ Sizes["linux/amd64"] > 0 && Sizes["linux/arm64"] > 0
func TestResolveFallsBackToDevRef(t *testing.T)  // Resolve("failcraft-services") == ("failcraft-services:dev", true, nil); Resolve("nope") errors naming "nope"
// cli/cmd/failcraft/main_test.go
func TestVersionFlag(t *testing.T)       // run([]string{"--version"}, a) == 0; out == "failcraft version dev\n"
func TestUnknownCommandExits1(t *testing.T) // run([]string{"nope"}, a) == 1; errOut contains `unknown command "nope"`
func TestExitCodeUnwraps(t *testing.T)   // exitCode(fmt.Errorf("x: %w", exitError{code: 3})) == 3; exitCode(nil) == 0
```

- [ ] **Step 2:** Run `cd cli && go test ./...`. Expected: FAIL (packages missing).
- [ ] **Step 3:** Implement the files above. Then run `go run ./cmd/pin-images` once (network) to fill in the digests and sizes. If `golangci-lint` is not on `PATH`, install it with the `go install …@<pinned v2.x>` line from `setup` (`$(go env GOPATH)/bin` must be on `PATH`).
- [ ] **Step 4:** Run `make go-test go-lint` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check biome.json`. Expected: PASS, and lint reports no issues.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Wire buyer schedule (Rust)

**Wave C — after P2a Task 14** (P2a complete; PD1 from P2a Task 9). It edits P2a's crates, so it never runs while a P2a task is open.

**Files:**
- Create: `schema/src/flashsale/real.rs`, `sims/flashsale/model/src/real.rs`, `sims/flashsale/model/tests/schedule.rs`
- Modify: `schema/src/flashsale/mod.rs` (`mod real; pub use real::…`), `schema/src/lib.rs` (crate-root re-exports), `sims/flashsale/model/src/lib.rs` (`pub mod real;`)

**Interfaces:**
- Consumes: PD1 `buyer_schedule(&Scenario, Seed) -> Vec<PlannedBuyer>` (P2a Task 9); `parse_and_validate`, `FlashSaleParams`, `Seed`; the P2a test helpers in `sims/flashsale/model/tests/common/mod.rs` (`request`, `preset`, `scenario_file`, `try_build`, `set`).
- Produces:

```rust
// schema/src/flashsale/real.rs  (Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq; deny_unknown_fields)
pub struct BuyerPlan {
    pub buyer: u32,
    pub rank: u32,                       // 0-based rank: position by (send_ns, buyer) (P2a D2)
    pub sku: String,                     // P2a buys skus[0] only
    pub arrive_ns: u64,
    pub send_ns: u64,                    // arrive_ns + think_time draw
    pub key: String,                     // "b{buyer}-i0" (P2a D8: key = (buyer, intent 0))
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_click_ns: Option<u64>,    // send_ns + delay, iff double_click and before the end
    pub retry_backoff_ns: Vec<u64>,      // PD1's values; len = max_attempts − 1
}
pub struct BuyerSchedule {
    pub timeout_ns: u64,                 // buyers.timeout_ms × 10^6: the client request timeout (P2a D3)
    pub plans: Vec<BuyerPlan>,           // sorted by (send_ns, buyer)
}
// sims/flashsale/model/src/real.rs
pub fn schedule(params: &FlashSaleParams, seed: Seed, end_ns: u64) -> BuyerSchedule
```

- `schedule` maps PD1 one-to-one, then cuts at the run end, as the model does (events at `t ≥ end` never fire): it keeps plans with `send_ns < end_ns`, and sets `double_click_ns` to `None` when `send_ns + delay ≥ end_ns`. It draws nothing itself.
- These two types are the CLI↔WASI contract. They are not exported to JSON Schema or TypeScript (ruling P6a-18); strict decoding on both sides and Task 4's tests guard them.

- [ ] **Step 0: Check PD1.** If `failcraft_sim_flashsale::buyer_schedule` does not exist, add it to the P2a crate exactly as PD1 specifies (including `buyer_schedule_drives_the_model`), and make `FlashSale::init` use it. Then run `cargo test --locked -p failcraft-registry --test golden` (it compares, never rewrites): if it fails, stop and report under "Rulings needed" (ruling P6a-27). No P6a task runs `make goldens`.
- [ ] **Step 1: Write failing tests:**

```rust
// sims/flashsale/model/tests/schedule.rs — `mod common;` (presets and scenarios via common::preset / scenario_file)
#[test] fn schedule_is_design_independent() { /* default scenario, seed 2a: preset 01 vs preset 04 params → identical BuyerSchedule */ }
#[test] fn schedule_is_seed_sensitive() { /* seed 1 vs seed 2 → plans differ */ }
#[test] fn plans_are_sorted_and_complete() { /* end u64::MAX: len == buyers.count; sorted by (send_ns, buyer); rank == index; send_ns >= arrive_ns; key == format!("b{}-i0", buyer); timeout_ns == 10_000_000_000 */ }
#[test] fn backoffs_follow_the_policy() { /* max_attempts 3, exponential{10,100} → [10_000_000, 20_000_000]; full_jitter{10,100} → [≤ 10_000_000, ≤ 20_000_000], not all equal across buyers; max_attempts 1 → empty */ }
#[test] fn double_click_share_matches_probability() { /* prob 0.25, 20_000 buyers → share of Some in 0.23..=0.27 */ }
#[test] fn schedule_cuts_at_the_end() { /* default scenario (2 s spike), end 1 s → every send_ns < 1e9, fewer than buyers.count plans; every double_click_ns < 1e9 */ }
#[test] fn wire_schedule_matches_model_buyers() { /* try_build(preset 01 + default scenario, seed 2a) vs schedule(.., u64::MAX): model.arrival_order() == plans' (send_ns, buyer);
    for every plan, buyer_plans()[buyer].0 == rank and .1 == double_click_ns.is_some(); .2 == double_click_ns − send_ns where Some */ }
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-sim-flashsale --test schedule`. Expected: FAIL.
- [ ] **Step 3:** Implement. Run `cargo fmt -p failcraft-schema -p failcraft-sim-flashsale`.
- [ ] **Step 4:** Run `cargo test --locked --workspace` (it includes `golden_cases_match`), `cargo clippy --locked --workspace --all-targets -- -D warnings` and `PATH=/opt/homebrew/bin:$PATH make schema-check`. Expected: PASS, with every golden unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Real-run checks and run-file types (Rust)

**Wave C — after Task 2** (PD2 and PD3 from P2a Task 10).

**Files:**
- Create: `schema/src/run_file.rs`, `sims/flashsale/model/tests/real.rs`, `testdata/real/real-run-input.json`
- Modify: `schema/src/flashsale/real.rs`, `schema/src/flashsale/mod.rs`, `schema/src/lib.rs`, `schema/src/bin/export_schemas.rs` (adds `run-file.schema.json`), `packages/schema-ts/scripts/gen.mjs` (`names` += `"run-file"`), `packages/schema-ts/src/index.ts` (exports `RunFile`, `RunMode`, `Environment`, `LedgerSummary`, `AppliedFault`), `sims/flashsale/model/src/real.rs`; generated: `schema/generated/run-file.schema.json`, `packages/schema-ts/src/generated.ts` (through `make schema`)

**Interfaces:**
- Consumes: `schedule` (Task 2); PD1 `buyer_schedule`; PD2 `checks::{evaluate, CheckFacts, SkuFacts, OrderFacts, OrderState, Undersold}` and PD3 `Check.estimate` (P2a Task 10); `parse_and_validate` and `Topology` (P2a Task 3, pub fields per P2a-24); `FlashSaleSummary`, `SkuOutcome`, `DomainEvent`, `DomainEventKind`; `TraceHasher` and `splitmix64` (engine-core); `hdrhistogram` (already a dependency of the sim crate).
- Produces the wire types below. Every `Option` field is `#[serde(default, skip_serializing_if = "Option::is_none")]`. Input types are `deny_unknown_fields`. Enums are `snake_case`.

```rust
// schema/src/flashsale/real.rs (added)
pub struct RealRunInput { pub request: RunRequest, pub duration_ns: u64, pub buckets: Vec<BucketSnapshot>,
    pub ledger: Vec<LedgerEntry>, pub db: DbSnapshot, pub payments: Vec<PaymentRecord> }
pub struct LedgerEntry { pub req: u64, pub buyer: u32, pub attempt: u32, pub kind: RequestKind, pub key: String,
    pub intended_ns: u64, pub sent_ns: u64, pub done_ns: u64, pub outcome: Outcome, pub status: u16,
    pub order: Option<u64>, pub code: Option<String> }
pub enum RequestKind { First, DoubleClick, Retry }
pub enum Outcome { Ok, SoldOut, LimitExceeded, PaymentFailed, Error, Timeout }   // P2a's outcome names
pub struct DbSnapshot { pub skus: Vec<SkuRow>, pub orders: Vec<OrderRow> }
pub struct SkuRow { pub id: String, pub stock_initial: u64, pub stock: i64 }
pub struct OrderRow { pub id: u64, pub req: u64, pub attempt: u32, pub buyer: u32, pub sku: String, pub qty: u32, pub key: String,
    pub status: OrderStatus, pub read_stock: Option<i64>, pub wrote_stock: Option<i64>, pub read_ns: Option<u64>,
    pub wrote_ns: Option<u64>, pub created_ns: u64, pub confirmed_ns: Option<u64>, pub payment: Option<String> }
pub enum OrderStatus { Pending, Confirmed, Cancelled }
pub struct PaymentRecord { pub id: String, pub order: u64, pub buyer: u32, pub key: String, pub status: PaymentStatus, pub created_ns: u64 }
pub enum PaymentStatus { Captured, Declined, Failed }
// schema/src/run_file.rs
pub struct RunFile { pub schema_version: u32, pub mode: RunMode, pub request: RunRequest, pub summary: RunSummary,
    pub buckets: Vec<BucketSnapshot>, pub environment: Option<Environment>, pub ledger_summary: Option<LedgerSummary> }
pub enum RunMode { Exact, Flow, Real }
pub struct Environment { pub target: String, pub cli_version: String, pub docker_version: String, pub compose_version: String,
    pub docker_os: String, pub docker_arch: String, pub docker_cpus: u32, pub docker_mem_bytes: u64,
    pub host_os: String, pub host_arch: String, pub images: BTreeMap<String, String> }
pub struct LedgerSummary { pub planned: u64, pub sent: u64, pub skipped_after_end: u64, pub outcomes: BTreeMap<String, u64>,
    pub max_lag_ns: u64, pub latency: HistSummary, pub faults: Vec<AppliedFault> }
pub struct AppliedFault { pub at_ns: u64, pub role: String, pub kind: String, pub error: Option<String> }
// sims/flashsale/model/src/real.rs (added)
pub fn real_summary(input: &RealRunInput, engine_version: &str) -> Result<RunSummary, String>
pub fn output_hash(buckets: &[BucketSnapshot], summary: &RunSummary) -> String // Engine::summary's algorithm; ignores the summary's two hashes
```

- Only `RunFile` (a file format, spec §8.5) is exported to JSON Schema and TypeScript; `RealRunInput` is CLI↔WASI only (ruling P6a-18).
- `real_summary` rules (exact):
  1. **Validation.** Return an `Err` naming the field if: `request.sim != "flashsale"`; `parse_and_validate` fails; an order names an SKU missing from `params.scenario.skus`; an order's `qty` is not 1 (the generator always sends 1, and the facts count orders); an order id exceeds `u32::MAX` (`order_created.order` is `u32`); or ledger `req` values repeat.
  2. **Event ids.** Assign an id, from 1, to every candidate witness event (ruling P6a-30): for each order in `id` order, `order_created`, then `read` if `read_stock` is set, then `write` if `wrote_stock` is set; then, for each captured payment in `id` order, `payment_captured`.
  3. **Facts** (PD2 `CheckFacts`):
     - `skus` from `params.scenario.skus` (`initial` = `stock`, `per_user_limit`); SKU index = position there.
     - `orders`: one per `OrderRow`. `key` = index of the key string in first-seen order (by order id); `needs_payment` = the checkout box has a `payment_provider` link; `captures` and `first_capture` from the captured payments with that `order`.
     - `ranks` from PD1 `buyer_schedule(&params.scenario, seed)` (every buyer, uncut).
     - `lost_updates`: within one SKU, confirmed orders that share `read_stock = v` and have `wrote_stock = v − 1` form a group. Each group of two or more gives one witness `[read(a), read(b), write(a), write(b)]`, where `a` and `b` are the first two orders by `read_ns`. Fallback when no confirmed order has a read value (conditional update): the confirmed orders beyond `initial`, in `confirmed_ns` order, each as `[order_created]`.
     - `undersold = Undersold::Estimate(min(Σ_sku max(0, initial − confirmed), number of ledger entries with outcome sold_out))` (spec §7.5).
     - `orphan_captures`: captured payments whose `order` has no row.
  4. **Evaluation.** `checks::evaluate(&facts)`; every check uses P2a's definition, and undersold is the labelled estimate.
  5. **Witness events.** Every event id a check references, sorted and deduplicated, as `DomainEvent`. `box` follows P2a: the stock-store box for `read`/`write`, the checkout box for `order_created`, the payment box for `payment_captured`. `buyer` and `attempt` come from the order (a payment's from its order, else 0); `t_ns` from `read_ns`, `wrote_ns`, `created_ns` or the payment's `created_ns`. Kinds: `read{sku, value: read_stock}`, `write{sku, value: wrote_stock}`, `order_created{order}`, `payment_captured`.
  6. **Summary fields:**
     - `events_processed = ledger.len()`, `end_time_ns = duration_ns`, `truncated = false`.
     - `result_hash`: FNV-1a over each ledger entry in `req` order (`write_u64` of `req`, `buyer`, the outcome's index in the enum order above, and `order` or 0), then `^ splitmix64(len)`.
     - `output_hash` = `output_hash(&input.buckets, &summary)`: `Engine::summary`'s algorithm (`engine/core/src/engine.rs`), replicated because `Metrics::buckets_hash` is crate-private. It is FNV-1a (`TraceHasher` as `io::Write`) over the JSON of each bucket in order, then over the JSON object of `engine_version`, `sim`, `seed`, `end_time_ns`, `events_processed`, `truncated` and `sim_summary` (sorted keys). The test `output_hash_matches_engine` pins the equivalence (ruling P6a-31).
  7. **`sim_summary`** = `FlashSaleSummary { checks, witness_events, skus, latency }`: `skus[i] = SkuOutcome { id, initial, confirmed, true_remaining: initial − non-cancelled orders, row_value: db stock }`; `latency` = an `hdrhistogram` (3 significant figures) of `done_ns − intended_ns` over the ledger.
- Fixture `testdata/real/real-run-input.json` (biome-formatted):
  - The request is preset `01-naive-rmw` with the default scenario, changed to: `buyers.count = 4`, `skus[0].stock = 2`, `skus[0].per_user_limit = 1`, seed `000000000000002a`, `duration_ms` 10000.
  - Orders (all qty 1, attempt 0):
    1. buyer 0, req 1, key `b0-i0`, confirmed, read 2, wrote 1;
    2. buyer 1, req 2, key `b1-i0`, confirmed, read 2, wrote 1;
    3. buyer 1, req 3 (a double click), key `b1-i0`, confirmed, read 1, wrote 0.
  - Ledger:
    1. req 1 → ok, order 1;
    2. req 2 → ok, order 2;
    3. req 3 → `double_click`, ok, order 3;
    4. req 4 (buyer 2) → `sold_out`;
    5. req 5 (buyer 3) → `sold_out`.
  - Payments: `pay_1`, `pay_2` and `pay_3` captured for orders 1–3, and `pay_4` captured for order 99 (an orphan).
  - SKU row: `stock_initial` 2, `stock` 0.

- [ ] **Step 0: Check PD2 and PD3.** If `failcraft_sim_flashsale::checks::evaluate` or `Check.estimate` is missing, add them to the P2a crate and schema exactly as PD2 and PD3 specify (including `evaluate_estimate_warns`), with `build_summary` calling `evaluate`, and run `PATH=/opt/homebrew/bin:$PATH make schema` for PD3. Then run `cargo test --locked -p failcraft-registry --test golden` (it compares, never rewrites): if it fails, stop and report under "Rulings needed" (ruling P6a-27).
- [ ] **Step 1: Write failing tests:**

```rust
// sims/flashsale/model/tests/real.rs — `mod common;`
#[test] fn fixture_checks_match_expected() { /* oversold fail value 1; duplicate_orders fail 1; per_user_limit fail 1;
    payment_order_match fail 1 with witness [payment_captured of pay_4]; undersold pass 0 with estimate == true;
    fairness value == share of winners (buyers 0, 1) whose PD1 rank < 2 */ }
#[test] fn lost_update_witness_names_both_reads() { /* oversold witnesses[0] -> 4 events: read{value 2} (order 1), read{value 2} (order 2), write{value 1}, write{value 1}; box "pg" */ }
#[test] fn undersold_estimate_warns_when_positive() { /* fixture with stock_initial 4 (and scenario stock 4): unsold 1, 2 sold-outs → undersold warn, value 1, estimate true, no witnesses */ }
#[test] fn model_output_has_no_estimate_field() { /* serialize a model run's sim_summary (preset 04, default scenario, 10 s): no "estimate" key anywhere */ }
#[test] fn rows_without_reads_fall_back_to_excess_orders() { /* 3 confirmed with read_stock None vs stock 2 → oversold 1; witness [[order_created of latest confirmed_ns]] */ }
#[test] fn rejects_bad_input() { /* sim "toy.single-queue"; order sku "nope"; qty 2; duplicate req; unknown field "extra" → Err containing "sim", "nope", "qty", "req", "extra" */ }
#[test] fn real_summary_fields() { /* events_processed 5; end_time_ns == duration_ns; truncated false; hashes are 16 hex; same input twice → same hashes */ }
#[test] fn output_hash_matches_engine() { /* try_build(preset 04 + default scenario, 3000 ms): step to the end collecting take_buckets();
    real::output_hash(&buckets, &engine.summary()) == engine.summary().output_hash */ }
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-sim-flashsale --test real`. Expected: FAIL.
- [ ] **Step 3:** Implement. Register `run-file.schema.json` in `export_schemas.rs`, add `"run-file"` to `gen.mjs`'s `names` (and fix its "Merge the … schemas" comment), export the five `RunFile` types from `index.ts`, then run `PATH=/opt/homebrew/bin:$PATH make schema`. Format: `cargo fmt -p failcraft-schema -p failcraft-sim-flashsale` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/real/real-run-input.json packages/schema-ts`.
- [ ] **Step 4:** Run `cargo test --locked --workspace` (it includes `golden_cases_match`), `cargo clippy --locked --workspace --all-targets -- -D warnings`, `PATH=/opt/homebrew/bin:$PATH make schema-check` and `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: PASS, with every golden unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: WASI engine and wazero runner

**Wave D — after Task 3 and Task 10** (not beside wave B: it changes what `make go-test` builds).

**Files:**
- Create: `engine/wasi/Cargo.toml`, `engine/wasi/src/main.rs`, `cli/internal/engine/engine.go`, `cli/internal/engine/types.go`, `cli/internal/engine/engine_test.go`
- Modify: `Cargo.toml` (adds the member `engine/wasi`; the first plain cargo command writes `Cargo.lock`'s new entry), `rust-toolchain.toml` (`targets = ["wasm32-unknown-unknown", "wasm32-wasip1"]`), `engine/registry/src/lib.rs`, `engine/wasm/src/lib.rs` (uses `failcraft_registry::engine_info()`), `Makefile` (also `setup` gains `rustup target add wasm32-wasip1`)

**Interfaces:**
- Consumes: `create_runner`, `sims`, `ENGINE_VERSION` and the central `EngineOptions::from_request` check (A9, after P2a Task 0); `failcraft_sim_flashsale::{SIM_ID, parse_and_validate, real::schedule, real::real_summary}` (Tasks 2–3); `assets.EngineWasm` and `assets.Sim` (Task 8).
- Produces (Rust):
  - `failcraft_registry::engine_info() -> EngineInfo` (`ENGINE_VERSION`, `SCHEMA_VERSION`, `PROTOCOL_VERSION`, `sims()`), now the single builder for the wasm and WASI bindings.
  - `failcraft_registry::buyer_schedule(request_json: &str) -> Result<String, String>`: the same order as `create_runner`. It parses the `RunRequest` (`"invalid request: …"`), calls `EngineOptions::from_request`, then dispatches on `sim`: `flashsale` → `parse_and_validate`, then `real::schedule(&params, req.seed, opts.end.as_ns())`, serialized; another sim in `sims()` → `"sim <id> has no real mode"`; anything else → `"unknown sim: <id>"`.
  - `failcraft_registry::real_summary(input_json: &str) -> Result<String, String>`: parses `RealRunInput`, dispatches on `request.sim` the same way, and calls `real::real_summary(&input, ENGINE_VERSION)`.
  - `engine/wasi/src/main.rs`:
    - `fn dispatch(cmd: &str, input: &str, out: &mut dyn std::io::Write) -> Result<(), String>`. Commands:

      | Command | Output |
      | --- | --- |
      | `info` | `EngineInfo` JSON |
      | `validate` | nothing; exit 0 when `create_runner` succeeds |
      | `run` | one `RunUpdate` JSON per line, stepping 100,000 events at a time |
      | `schedule` | `BuyerSchedule` JSON |
      | `real-summary` | `RunSummary` JSON |

      Anything else gives `Err("unknown command <x>; expected info|validate|run|schedule|real-summary")`.
    - `main` reads all of stdin, calls `dispatch` with `argv[1]`, writes `Err` to stderr, and returns `ExitCode::FAILURE`.
- Produces (Go):

```go
// internal/engine
type Engine struct{ /* wazero.Runtime + CompiledModule */ }
func New(ctx context.Context, wasm []byte) (*Engine, error)
func (e *Engine) Close(ctx context.Context) error
func (e *Engine) Info(ctx context.Context) (EngineInfo, error)
func (e *Engine) Validate(ctx context.Context, request []byte) error
func (e *Engine) Run(ctx context.Context, request []byte) (RunSummary, []json.RawMessage, error)
func (e *Engine) Schedule(ctx context.Context, request []byte) (BuyerSchedule, error)
func (e *Engine) RealSummary(ctx context.Context, in RealRunInput) (RunSummary, error)
```

  - `types.go` holds Go mirrors with identical JSON names: `RunRequest{SchemaVersion, Sim, Engine, Seed string, DurationMS, Params json.RawMessage, Options RunOptions}`, `RunOptions`, `RunSummary` (with `SimSummary json.RawMessage`), `BucketSnapshot`, `HistSummary`, `EngineInfo`, `BuyerPlan` (`DoubleClickNs *uint64` with `omitempty`), `BuyerSchedule` (`TimeoutNs`, `Plans`), `LedgerEntry` (`Order *uint64` and `Code string`, both `omitempty`; outcome strings `ok | sold_out | limit_exceeded | payment_failed | error | timeout`), `RealRunInput`, `DbSnapshot`, `SkuRow`, `OrderRow` (with `Attempt`), `PaymentRecord`, `RunFile`, `Environment`, `LedgerSummary`, `AppliedFault`. Rule for every mirror: a Rust `Option<T>` is a Go `*T` (or `string` for `Option<String>`) with `omitempty`, so Go never sends a field the Rust `deny_unknown_fields` side does not expect.
  - Runtime setup:
    - `wazero.NewRuntimeConfig().WithCloseOnContextDone(true).WithMemoryLimitPages(16384)` (1 GiB), then `wasi_snapshot_preview1.MustInstantiate`.
    - Each call instantiates the module with `WithName("")`, args `failcraft-engine <cmd>`, and buffers for stdin, stdout and stderr. No FS, clock or random source is configured.
    - If `ctx.Err() != nil` when the call returns, the error wraps `ctx.Err()` (wazero reports a cancelled context as an exit with a reserved code). Otherwise a `*sys.ExitError` (wazero returns one only for a non-zero exit) becomes `fmt.Errorf("engine %s: %s", cmd, strings.TrimSpace(stderr))`.
  - Makefile targets (each added to `.PHONY`):

    | Target | Does |
    | --- | --- |
    | `wasi` | `cargo build --locked -p failcraft-engine-wasi --target wasm32-wasip1 --release` |
    | `cli-wasm` | `wasi`, then copy `target/wasm32-wasip1/release/failcraft-engine-wasi.wasm` → `cli/internal/assets/dist/engine.wasm` |
    | `cli-web` | `engine-assets`, then `pnpm --filter @failcraft/web build`, then replace `cli/internal/assets/dist/web` with `apps/web/out` |
    | `cli-assets` | `cli-wasm cli-sims cli-web` |

    - `go-test` now depends on `cli-wasm cli-sims` (Task 8 added `cli-sims`), and `cli` on `cli-assets`, so `make cli` needs `PATH=/opt/homebrew/bin:$PATH` from now on.

- [ ] **Step 1: Write failing tests:**

```rust
// engine/wasi/src/main.rs #[cfg(test)]
#[test] fn info_reports_registry() { /* dispatch("info") → EngineInfo with protocol_version 1 and sims containing "flashsale" */ }
#[test] fn run_streams_updates_ending_in_done() { /* case "seed42-l800-m1000-10s" of testdata/goldens/toy-single-queue.json (read via CARGO_MANIFEST_DIR):
    last line is {"type":"done"} and its result_hash equals the case's result_hash (no hard-coded hash, R23) */ }
#[test] fn errors_are_messages() { /* dispatch("run","{not json") Err starts "invalid request"; dispatch("bogus","") Err names the command list */ }
#[test] fn toy_has_no_real_mode() { /* dispatch("schedule", that toy request) Err == "sim toy.single-queue has no real mode" */ }
```

```go
// cli/internal/engine/engine_test.go — the wasm comes from assets.EngineWasm()
func TestGoldensMatchViaWASI(t *testing.T)   // every case of ../../../testdata/goldens/*.json: Run → summary result_hash, output_hash, events_processed equal the file
func TestInfo(t *testing.T)                  // ProtocolVersion == 1; Sims contains "flashsale"
func TestScheduleIsDeterministic(t *testing.T) // preset 01 + default scenario (assets.Sim), duration 10000: two calls deep-equal; len(Plans) == buyers.count; TimeoutNs == 10_000_000_000
func TestEngineErrorsCarryMessage(t *testing.T) // Validate([]byte("{")) error contains "invalid request"
func TestContextCancelStopsRun(t *testing.T) // toy request with duration_ms 100_000_000 and options.bucket_ms 100_000 (1,000 buckets, inside MAX_BUCKETS) and a 50 ms context → within 2 s, errors.Is(err, context.DeadlineExceeded)
```

- [ ] **Step 2:** Run `cargo test -p failcraft-engine-wasi` (plain, so it writes `Cargo.lock`), then `make cli-wasm cli-sims && cd cli && go test ./internal/engine/`. Expected: FAIL.
- [ ] **Step 3:** Implement. Run `cargo fmt -p failcraft-engine-wasi -p failcraft-registry -p failcraft-engine-wasm`.
- [ ] **Step 4:** Run `cargo test --locked --workspace && cargo clippy --locked --workspace --all-targets -- -D warnings && make go-test go-lint`. Expected: PASS. Every golden matches through WASI, which proves the CLI build is bit-identical to the native and browser builds.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Services module, shared helpers and fakepay

**Wave A — after Task 1** (no P2a dependency).

**Files:**
- Create: `services/go.mod`, `services/Dockerfile`, `services/.dockerignore`, `services/internal/svc/{http.go,metrics.go,metricid.go}`, `services/internal/svc/svc_test.go`, `services/internal/dist/dist.go`, `services/internal/dist/dist_test.go`, `services/internal/fakepay/{fakepay.go,store.go}`, `services/internal/fakepay/fakepay_test.go`, `services/cmd/fakepay/main.go`, `testdata/conformance/fakepay.json`, `testdata/real/fakepay-config.json`
- Modify: `go.work` (`use ./services`), `Makefile` (`GO_MODULES := cli services`; `services-image: docker build -t failcraft-services:dev services`), `cli/internal/images/images_test.go`

**Interfaces:**
- Produces:

```go
// internal/svc
func MetricID(name string, labels ...string) string // labels as k,v pairs; output sorted by key, `name{k="v",...}`; no labels → name
type Metrics struct{ /* mutex-guarded */ }
func NewMetrics() *Metrics
func (m *Metrics) Inc(id string, n uint64)
func (m *Metrics) SetGauge(id string, v float64)
func (m *Metrics) Observe(id string, ns int64)  // HDR 1 ns..60 s, 3 significant figures
func (m *Metrics) Drain() Drained               // counters and histograms since the last drain, then zeroed; gauges current
func (m *Metrics) Reset()
type Drained struct {
    Counters   map[string]uint64  `json:"counters"`
    Gauges     map[string]float64 `json:"gauges"`
    Histograms map[string]string  `json:"histograms"` // hdrhistogram-go V2 compressed, base64
}
func WriteJSON(w http.ResponseWriter, status int, v any)
func DecodeJSON(w http.ResponseWriter, r *http.Request, v any) error // http.MaxBytesReader 64 KiB, DisallowUnknownFields, exactly one value
func Serve(ctx context.Context, addr string, h http.Handler) error   // ReadHeaderTimeout 5 s, IdleTimeout 120 s, 5 s graceful shutdown on ctx done
func Healthcheck(url string) int                                     // GET with a 2 s timeout; 0 on 200, else 1
func MountAdmin(mux *http.ServeMux, m *Metrics, ready func(context.Context) error) // GET /healthz, GET /readyz, POST /admin/metrics/drain
// internal/dist  — JSON {"kind":"constant","ns"} | {"kind":"uniform","min_ns","max_ns"} | {"kind":"exponential","mean_ns"} | {"kind":"log_normal","median_ns","sigma"}
type Dist struct{ Kind string; Ns, MinNs, MaxNs, MeanNs, MedianNs uint64; Sigma float64 } // custom strict UnmarshalJSON
func (d Dist) Sample(r *rand.Rand) time.Duration // math/rand/v2; log_normal = median·exp(σ·NormFloat64)
// internal/fakepay
type Config struct {
    BoxID       string    `json:"box_id"`
    Latency     dist.Dist `json:"latency"`
    FailProb    float64   `json:"fail_prob"`            // → 402 card_declined
    ErrorProb   float64   `json:"error_prob"`           // → 500 api_error
    UnknownProb float64   `json:"unknown_outcome_prob"` // capture, then drop the connection without a response
}
func New(cfg Config) *Server
func (s *Server) Handler() http.Handler
```

- **fakepay HTTP API:**

  | Endpoint | Behaviour |
  | --- | --- |
  | `POST /v1/payments` | Header `Idempotency-Key` (required, `^[A-Za-z0-9._:-]{1,128}$`). Body `{"order":u64,"buyer":u32,"amount":u64}`. |
  | `GET /admin/snapshot` | `{"payments":[{"id","order","buyer","key","status":"captured"\|"declined"\|"failed","created_unix_ns"}],"inflight":n}`, one record per new key, in creation order. |
  | `POST /admin/reset` | Body `{"seed":"<16 hex>"}`. Clears the store and the payments, resets the metrics, sets the seed. |
  | `POST /admin/config` | Partial update of `fail_prob`, `error_prob`, `unknown_outcome_prob` and `latency`. |
  | `MountAdmin` routes | `/healthz`, `/readyz`, `POST /admin/metrics/drain` |

- **`POST /v1/payments` responses:**
  - `200 {"id":"pay_<n>","status":"captured","order","amount"}`
  - `402 {"error":{"type":"card_error","code":"card_declined"}}`
  - `500 {"error":{"type":"api_error"}}`
  - `400 {"error":{"type":"idempotency_error","code":"idempotency_key_reuse"}}`: the same key with a different `(order, buyer, amount)`.
  - `409 {"error":{"type":"idempotency_error","code":"concurrent_request"}}`: the same key while the first request is still in flight.
- **Outcome algorithm (exact):**
  1. Create `rand.New(rand.NewPCG(seed, fnv64a(key)))`.
  2. Draw in this order: the latency, then `u1`, `u2`, `u3`.
  3. Sleep for the latency.
  4. If `u1 < error_prob` → 500. Else if `u2 < fail_prob` → 402. Else capture.
  5. Store the first response, 500s included, and replay it for the same key.
  6. If the payment was captured and `u3 < unknown_outcome_prob`, hijack the connection and close it without a response.
- `cmd/fakepay`:
  - Reads `FAILCRAFT_CONFIG` (JSON `Config`, strict) and `PORT` (default 8080).
  - `fakepay health` exits with `Healthcheck("http://127.0.0.1:8080/readyz")`.
- **Dockerfile:**
  - Stage 1: `FROM <images.json golang ref> AS build`; `CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/ ./cmd/...`.
  - Stage 2: `FROM <images.json distroless-static ref>`; `COPY --from=build /out/ /`; `USER nonroot:nonroot`.
  - So the binaries are `/fakepay` and, from Task 7, `/checkout`.
- **Conformance vectors** `testdata/conformance/fakepay.json`. Shape:
  - Top level: `{"version":1,"cases":[{"name","seed","config","steps":[…]}]}`.
  - Step operations:
    - `{"op":"pay","key","order","amount","expect":{"status","payment_status"?,"code"?,"same_body_as"?:stepIndex,"no_response"?:true}}`
    - `{"op":"pay_concurrent","count","key","order","amount","expect_statuses":[…]}` (compared as a multiset)
    - `{"op":"config","config":{…}}`
    - `{"op":"reset","seed"}`
    - `{"op":"snapshot","expect":{"payments":[{"key","status"}],"inflight"}}`

  The cases (exact):

  | Case | Steps and expectations |
  | --- | --- |
  | `captures-and-replays` | pay `k1` → 200 captured; pay `k1` again → 200 with the same body as step 0; snapshot shows 1 payment |
  | `stores-500s` | with `error_prob` 1: pay `k1` → 500; set `error_prob` to 0; pay `k1` → 500 with the same body; pay `k2` → 200 |
  | `key-reuse-different-params` | pay `k1` amount 100 → 200; pay `k1` amount 200 → 400 `idempotency_key_reuse` |
  | `concurrent-duplicate` | latency constant 200 ms; `pay_concurrent` count 2 → statuses [200, 409] |
  | `declines` | `fail_prob` 1 → 402 `card_declined`; snapshot status `declined` |
  | `unknown-outcome` | `unknown_outcome_prob` 1: pay `k1` → no response; snapshot shows `k1` captured; pay `k1` → 200 captured (the replay is the reconciliation path) |
  | `deterministic-per-key` | `fail_prob` 0.5: pay `k1`…`k20` in order; reset with the same seed; pay `k20`…`k1` → each key gets the same status as before |

  P2b's Rust model must pass the same file.
- Fixture `testdata/real/fakepay-config.json`: `{"box_id":"pay","latency":{"kind":"constant","ns":2000000},"fail_prob":0.1,"error_prob":0,"unknown_outcome_prob":0}`

- [ ] **Step 1: Write failing tests:**

```go
// internal/svc
func TestMetricIDSortsLabels(t *testing.T) // MetricID("requests_total","outcome","ok","box","lb") == `requests_total{box="lb",outcome="ok"}`; MetricID("queue_depth") == "queue_depth"
func TestDrainZeroesCountersKeepsGauges(t *testing.T)
func TestDrainedHistogramDecodes(t *testing.T) // Observe 1..1000 µs → decode → TotalCount 1000; ValueAtQuantile(99) within 1% of 990 µs (quantiles are in percent)
func TestDecodeJSONRejectsUnknownAndLarge(t *testing.T) // unknown field → error; 65 KiB body → error
// internal/dist
func TestSampleMeans(t *testing.T) // 100k draws: exponential mean within 2%; uniform within [min,max]; constant exact; log_normal median within 3%
func TestUnknownKindAndFieldsRejected(t *testing.T)
// internal/fakepay
func TestConformanceVectors(t *testing.T) // every case of ../../../testdata/conformance/fakepay.json against httptest.NewServer(New(cfg).Handler())
func TestConfigFixtureDecodesStrictly(t *testing.T) // testdata/real/fakepay-config.json → expected Config; with an extra field → error
func TestBadKeyIs400(t *testing.T)
// cli/internal/images (added)
func TestDockerfileBaseImagesArePinned(t *testing.T) // ../../../services/Dockerfile FROM lines equal the images.json refs of golang and distroless-static
```

- [ ] **Step 2:** Run `cd services && go test ./...`. Expected: FAIL.
- [ ] **Step 3:** Implement. Format the two JSON files with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/conformance/fakepay.json testdata/real/fakepay-config.json` (P2a Task 12 later runs `biome format --write testdata/conformance`, which must find nothing to change).
- [ ] **Step 4:** Run `make go-test go-lint services-image`. Expected: PASS. `docker run --rm failcraft-services:dev /fakepay health` exits 1, because nothing is listening; that proves the binary runs as non-root.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Checkout purchase core against real Postgres

**Wave A — after Task 5.** It reads only P2a's landed schema shapes (`StockStrategy`, `Isolation`, `PerUserLimitCheck`).

**Files:**
- Create: `cli/internal/flashsale/migrations/001_init.sql`, `services/internal/checkout/{store.go,strategy.go,errors.go}`, `services/internal/checkout/store_integration_test.go` (`//go:build integration`), `services/internal/checkout/strategy_test.go`, `services/internal/testpg/testpg.go`, `testdata/conformance/checkout.json`
- Modify: `Makefile` (`go-integration: services-image`, then `go test -race -tags integration ./...` in each module; add it to `.PHONY`)

**Interfaces:**
- Produces the migration below. It is the DB contract shared by the CLI and checkout. It deliberately has **no foreign key from orders to skus**: the FK's `FOR KEY SHARE` lock would add contention the model does not have.

```sql
CREATE TABLE IF NOT EXISTS skus (id text PRIMARY KEY, stock bigint NOT NULL, stock_initial bigint NOT NULL,
  version bigint NOT NULL DEFAULT 0, per_user_limit integer);
CREATE TABLE IF NOT EXISTS orders (id bigserial PRIMARY KEY, req bigint NOT NULL, attempt integer NOT NULL,
  buyer integer NOT NULL, sku text NOT NULL, qty integer NOT NULL CHECK (qty > 0), key text NOT NULL, slot integer,
  status text NOT NULL CHECK (status IN ('pending','confirmed','cancelled')),
  read_stock bigint, wrote_stock bigint, read_at timestamptz, wrote_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(), confirmed_at timestamptz, cancelled_at timestamptz, payment_id text);
CREATE UNIQUE INDEX IF NOT EXISTS orders_buyer_slot ON orders (buyer, sku, slot) WHERE slot IS NOT NULL AND status <> 'cancelled';
CREATE TABLE IF NOT EXISTS idempotency_keys (key text PRIMARY KEY, status text NOT NULL CHECK (status IN ('in_flight','done')),
  http_status integer, body jsonb, created_at timestamptz NOT NULL DEFAULT clock_timestamp());
GRANT SELECT, INSERT, UPDATE, DELETE ON skus, orders, idempotency_keys TO failcraft_app;
GRANT USAGE, SELECT ON SEQUENCE orders_id_seq TO failcraft_app;
```

```go
// internal/checkout
type Strategy struct{ Kind string; MaxRetries uint32 } // naive_rmw | select_for_update | optimistic | conditional_update
func ParseStrategy(raw json.RawMessage) (Strategy, error)  // P2a StockStrategy JSON (the postgres box's `strategy`), strict
func ParseIsolation(s string) (pgx.TxIsoLevel, error)      // read_committed | repeatable_read | serializable
type Store struct {
    Pool      *pgxpool.Pool
    Strategy  Strategy
    Iso       pgx.TxIsoLevel
    Limit     string                   // none | naive | unique_constraint
    Direct    bool                     // no payment link: insert the order as confirmed (P2a D5)
    AppTime   func() time.Duration     // one app_time sample; called once per transaction where P2a places it (A7); nil = none
    OnAcquire func(wait time.Duration) // every connection acquisition, 0 included (pool_wait_ns); nil = none
}
type Attempt struct{ Req uint64; Attempt uint32; Buyer uint32; SKU string; Qty uint32; Key string }
type Result struct{ Outcome string; Order uint64; Code string } // Outcome: ok (order pending, or confirmed when Direct) | sold_out | limit_exceeded | error
func (s *Store) Reserve(ctx context.Context, a Attempt) Result   // exactly one transaction at s.Iso, acquire included; never returns a Go error
func (s *Store) Confirm(ctx context.Context, order uint64, paymentID string) error // pending → confirmed; no-op when not pending
func (s *Store) Cancel(ctx context.Context, order uint64) error  // one transaction: pending → cancelled + restore; no-op when not pending
func codeOf(err error) string // SQLSTATE 40001 or 40P01 → "40001"; 53300 → "too_many_clients"; 23505 → "unique_violation";
                              // context.DeadlineExceeded or 57014 → "timeout"; else "internal"
// internal/testpg
func Start(t *testing.T, maxConnections int) (superDSN, appDSN string)
```

- `testpg.Start`:
  - Uses testcontainers-go's postgres module with the `postgres` ref read from `../../../cli/internal/images/images.json`.
  - Adds the arguments `-c max_connections=<n+3> -c superuser_reserved_connections=3`.
  - Creates the role `failcraft_app` with password `test`, then applies `../../../cli/internal/flashsale/migrations/001_init.sql`.
- **Reserve** runs one transaction (A7). `v` is the stock read; the order insert records `read_stock`, `wrote_stock`, `read_at` and `wrote_at` from `clock_timestamp()`. `[count]` is the naive per-user count, present only when `Limit = naive`; it is the transaction's first statement (P2a D9).

  | Strategy | Steps |
  | --- | --- |
  | `naive_rmw` | `[count]` → `SELECT stock` → `AppTime()` → if `v < qty`: commit, `sold_out` → `UPDATE skus SET stock = $v_minus_qty` (a literal) → insert the order → commit |
  | `select_for_update` | the same, but the read is `SELECT stock … FOR UPDATE` |
  | `optimistic` | `[count]` → `SELECT stock, version` → `AppTime()` → if `v < qty`: commit, `sold_out` → `UPDATE … SET stock = $lit, version = version + 1 WHERE id = $1 AND version = $ver`; 0 rows: roll back, `error` with code `conflict` (the server re-runs it after the backoff, Task 7) → insert → commit |
  | `conditional_update` | `[count]` → `AppTime()` → `UPDATE skus SET stock = stock - $qty WHERE id = $1 AND stock >= $qty RETURNING stock`; 0 rows: commit, `sold_out` → insert (`wrote_stock` = the returned value, `read_stock` NULL) → commit |

- **Per-user limit.** `per_user_limit` is read from the `skus` row; NULL means no limit.

  | Mode | Behaviour |
  | --- | --- |
  | `naive` | `[count]` = `SELECT coalesce(sum(qty),0) FROM orders WHERE buyer=$1 AND sku=$2 AND status <> 'cancelled'`; if that plus `qty` is over the limit: commit, `limit_exceeded` |
  | `unique_constraint` | P2a validation guarantees limit 1 (P2a-5), so the insert carries `slot = 1` and the unique index decides: a 23505 (an existing or concurrent non-cancelled order of the buyer) gives `limit_exceeded` with code `unique_violation`, never retried (P2a D7, D9) |

- **Cancel** marks the order cancelled (`WHERE status='pending'`; 0 rows → no-op), then restores `qty` with the strategy's own write, in the same transaction (P2a's restore programs):

  | Strategy | Restore |
  | --- | --- |
  | naive | read → `AppTime()` → literal `v + qty` |
  | FOR UPDATE | locking read → `AppTime()` → literal write |
  | optimistic | read → `AppTime()` → versioned write; 0 rows → roll back and return an error (the server retries, Task 7) |
  | conditional | `stock = stock + qty` (no app time) |

- Vectors `testdata/conformance/checkout.json` (biome-formatted). Shape:
  - Top level: `{"version":1,"cases":[{"name","strategy":{…P2a JSON…},"isolation","per_user_limit_check","sku":{"id","stock","per_user_limit"},"steps":[…]}]}`.
  - Step operations: `{"op":"reserve","buyer","expect":"ok"|"sold_out"|"limit_exceeded","stock":after}` and `{"op":"cancel","order_of_step":i,"stock":after}`.

  The cases:

  | Case | Steps and expectations |
  | --- | --- |
  | `sells-until-sold-out` | for each of the 4 strategies at `read_committed`, plus `conditional_update` at `repeatable_read`: stock 2; reserve buyers 1, 2, 3 → ok (stock 1), ok (stock 0), `sold_out` (stock 0); cancel step 0 → stock 1 |
  | `naive-limit-sequential` | per-user limit 1: buyer 1 → ok, then buyer 1 → `limit_exceeded` |
  | `unique-limit-sequential` | the same as above, with `unique_constraint` |

  These cases are deterministic, so the Rust model can adopt the file later (spec §8.8).

- [ ] **Step 1: Write failing tests:**

```go
// strategy_test.go (unit)
func TestParseStrategyAndIsolation(t *testing.T) // all 4 kinds incl. {"kind":"optimistic","max_retries":5}; unknown kind or field → error
func TestCodeOf(t *testing.T)                    // pgconn.PgError codes and context errors map as listed
// store_integration_test.go (integration; 200 concurrent Reserve calls, AppTime 2 ms, stock 50, pool 32)
func TestConformanceVectors(t *testing.T)
func TestNaiveLosesUpdatesUnderConcurrency(t *testing.T)   // non-cancelled orders > 50 − final stock, i.e. at least one lost update
func TestConditionalNeverOversells(t *testing.T)           // orders == 50, final stock 0, the other results sold_out
func TestSelectForUpdateNeverOversells(t *testing.T)       // orders == 50, final stock 0
func TestOptimisticConflictsNeverOversell(t *testing.T)    // some results are error with Code "conflict"; orders ≤ 50; orders == 50 − final stock
func TestRepeatableReadTurnsLostUpdatesInto40001(t *testing.T) // naive + RR: some Code "40001"; orders == 50 − final stock
func TestNaiveLimitCanBeExceeded(t *testing.T)             // per_user_limit 1, naive, 20 concurrent same-buyer attempts → that buyer's orders > 1
func TestUniqueConstraintLimitHolds(t *testing.T)          // same load with unique_constraint → exactly 1 order; every other result limit_exceeded with Code "unique_violation"
func TestAppTimeOncePerTransaction(t *testing.T)           // counting AppTime: one call per Reserve for each of the 4 strategies; naive Cancel 1 call, conditional Cancel 0
func TestDirectInsertsConfirmed(t *testing.T)              // Direct: Reserve → ok, the order row is confirmed; Confirm is a no-op
func TestTooManyClients(t *testing.T)                      // maxConnections 10, pool MaxConns 30, 30 concurrent → some Code "too_many_clients"
func TestTimeoutCode(t *testing.T)                         // a second tx holds FOR UPDATE; Reserve with a 50 ms context → Code "timeout"
func TestCancelRestoresStock(t *testing.T)                 // each strategy: Cancel restores qty; a second Cancel is a no-op
```

- [ ] **Step 2:** Run `cd services && go test -tags integration ./internal/checkout/`. Expected: FAIL.
- [ ] **Step 3:** Implement. pgx gives `pgx.TxOptions{IsoLevel: s.Iso}`, and every query is parameterized; only a strategy's constant SQL strings vary. Format `testdata/conformance/checkout.json` with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/conformance/checkout.json`.
- [ ] **Step 4:** Run `make go-test go-lint` and `cd services && go test -race -tags integration ./internal/checkout/` (Docker running). Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Checkout HTTP service

**Wave A — after Task 6.** It follows P2a's checkout semantics (A7), not P2a code.

**Files:**
- Create: `services/internal/checkout/{config.go,server.go,idempotency.go,payment.go}`, `services/internal/checkout/config_test.go`, `services/internal/checkout/server_integration_test.go` (`//go:build integration`), `services/cmd/checkout/main.go`, `testdata/real/checkout-config.json`

**Interfaces:**
- Consumes: `Store`, `Attempt`, `Result` (Task 6); `svc.*`, `dist.Dist` and `fakepay` (Task 5).
- Produces:

```go
type Config struct {   // FAILCRAFT_CONFIG; strict
    BoxID    string       `json:"box_id"`
    Replica  uint32       `json:"replica"`
    Checkout CheckoutBox  `json:"checkout"` // the P2a checkout box without id/kind
    Store    StoreLink    `json:"store"`
    Payment  *PaymentLink `json:"payment"`  // null when the design has no payment_provider link
}
type CheckoutBox struct {
    Replicas, ThreadsPerReplica, PoolSize uint32 // json: replicas, threads_per_replica, pool_size
    AppTime           dist.Dist   `json:"app_time"`
    Idempotency       bool        `json:"idempotency"`
    PerUserLimitCheck string      `json:"per_user_limit_check"`
    DBTimeoutMS       uint32      `json:"db_timeout_ms"`
    Retry             RetryPolicy `json:"retry"`
}
type RetryPolicy struct{ MaxAttempts uint32 `json:"max_attempts"`; Backoff Backoff `json:"backoff"` }
type Backoff struct{ Kind string; MS, BaseMS, CapMS uint32 } // json: kind, ms, base_ms, cap_ms (omitempty)
type StoreLink struct{ BoxID string `json:"box_id"`; Strategy json.RawMessage `json:"strategy"`; Isolation string `json:"isolation"` } // from the postgres box
type PaymentLink struct{ BoxID string `json:"box_id"`; URL string `json:"url"`; TimeoutMS uint32 `json:"timeout_ms"` }       // timeout_ms from the payment box
func LoadConfig(raw []byte) (Config, error)
func NewServer(ctx context.Context, cfg Config, dsn string) (*Server, error) // pgxpool MaxConns = pool_size, MinConns = 0
func (s *Server) Handler() http.Handler
func (s *Server) Close()
```

- `cmd/checkout`:
  - Reads `FAILCRAFT_CONFIG`, `FAILCRAFT_DSN` (kept out of the JSON so the fixture holds no secret) and `PORT` (default 8080).
  - `checkout health` exits with `Healthcheck(".../readyz")`.
  - `/readyz` returns 200 only when `pool.Ping` succeeds within 1 s.
- `POST /admin/reset {"seed":"<16 hex>"}` zeroes the metrics and reseeds the replica RNG with `PCG(seed, replica)`.
- `backoff(n)` below is the checkout's `retry.backoff` for retry n (1-based): `none` → 0; `fixed` → ms; `exponential` → min(cap, base·2^(n−1)); `full_jitter` → `rng.Int64N(min(cap, base·2^(n−1)) + 1)` (ms → `time.Duration`).
- **`POST /checkout`** takes the headers `Idempotency-Key` (`^[A-Za-z0-9._:-]{1,128}$`), `X-Request-Id` (u64 > 0) and `X-Attempt` (u32), and the body `{"buyer":u32,"sku":string,"qty":u32≥1}`. After validation, the flow runs under `context.WithoutCancel(r.Context())`: a client that times out or disconnects does not stop server-side work (P2a D3). Steps, in this order:
  1. **Validate.** On failure: `400 {"outcome":"error","code":"bad_request"}`.
  2. **Thread slot.** Take one of `threads_per_replica` slots from a FIFO channel and hold it until the response is written, payment included (P2a D5). The gauge `queue_depth{box}` holds the number of waiters. There is no app-time sleep here: `app_time` is spent inside the transactions (A7, Task 6's `Store.AppTime`).
  3. **Idempotency claim** (if enabled; P2a D8):
     - `INSERT INTO idempotency_keys(key,status) VALUES ($1,'in_flight') ON CONFLICT DO NOTHING`.
     - If the key exists and is `done`, replay the stored `http_status` and `body`.
     - If it is `in_flight`, poll every 5 ms, still holding the thread, until it is `done` (replay it) or gone (the owner failed: respond `503 {"outcome":"error","code":"idempotency_owner_failed"}`), for at most `db_timeout_ms + payment.timeout_ms`; then respond `503` with code `timeout`.
  4. **Reserve with retries.**
     - Wrap `Store.Reserve` in a failsafe-go retry policy: `retrypolicy.NewBuilder[Result]().HandleIf(code ∈ {40001, timeout, too_many_clients}).WithMaxAttempts(max(1, max_attempts)).ReturnLastFailure().OnRetry(→ retries_total)`, with `WithDelayFunc` returning `backoff(attempt)`.
     - Each Reserve call gets its own `context.WithTimeout(db_timeout_ms)`, which bounds the acquire plus the transaction (ruling P6a-13). `Store.OnAcquire` records `pool_wait_ns{box}`.
     - `errors_total{box,code}` counts each Reserve result whose code is one of `40001`, `timeout`, `too_many_clients`, `unique_violation`. Other codes (`conflict`, `internal`) are not metric labels (ruling P6a-8).
     - **Optimistic re-run:** if the final result has code `conflict` and fewer than `max_retries` re-runs have happened, count `retries_total{box}`, sleep `backoff(n)` (n = the re-run number), and run step 4 again as a fresh execution. Otherwise the outcome is `error` with code `conflict` (P2a D7).
  5. **Payment** (if linked):
     - `POST {url}/v1/payments` with `Idempotency-Key: order-<id>`, body `{"order","buyer","amount":qty*100}`, and the client timeout `timeout_ms`.
     - 200 → `Confirm(order, id)`. Anything else (402, 5xx, timeout, EOF) → `Cancel(order)`, and the outcome is `payment_failed`.
     - **Compensations land** (P2a D7, P2a-4): `Confirm` and `Cancel` are retried on any error, each try under its own `db_timeout_ms` context, after `backoff(n)`, with no attempt cap, until they succeed or the server shuts down. Both are no-ops once the order has left `pending`, so retries are safe.
     - Without a payment link, `Store.Direct` is set and Reserve already inserted the order as confirmed.
  6. **Idempotency finish** (if enabled): for a business outcome (`ok`, `sold_out`, `limit_exceeded`, `payment_failed`), `UPDATE idempotency_keys SET status='done', http_status=$2, body=$3`; for `error`, `DELETE FROM idempotency_keys WHERE key=$1`, so a retry re-executes (P2a D8).
  7. **Respond and count.**

     | Outcome | Status |
     | --- | --- |
     | `ok` | 200 |
     | `sold_out` | 409 |
     | `limit_exceeded` | 409 |
     | `payment_failed` | 402 |
     | `error` | 503 |

     The body is `{"outcome", "order_id"?, "code"?}`. Count `requests_total{box,outcome}`, and `orders_confirmed_total{sku}` when the outcome is `ok`.

  Every metric `box` label is `cfg.BoxID`.
- Fixture `testdata/real/checkout-config.json` (biome-formatted) uses `box_id` `checkout`, replica 1:
  - `checkout`: replicas 2, threads 8, pool 10, `app_time` `{"kind":"log_normal","median_ns":2000000,"sigma":0.5}`, idempotency false, `per_user_limit_check` `none`, `db_timeout_ms` 1000, retry `{"max_attempts":3,"backoff":{"kind":"full_jitter","base_ms":5,"cap_ms":50}}`;
  - `store`: `{box_id "pg", strategy {"kind":"naive_rmw"}, isolation "read_committed"}`;
  - `payment`: `{box_id "pay", url "http://fc-toxiproxy:18080", timeout_ms 1000}`.

- [ ] **Step 1: Write failing tests:**

```go
// config_test.go (unit)
func TestConfigFixtureDecodesStrictly(t *testing.T) // ../../../testdata/real/checkout-config.json → expected values; an extra field → error
// server_integration_test.go — testpg + httptest(fakepay.New(...).Handler()) as the payment URL
func TestSellsAndConfirms(t *testing.T)            // stock 3, 3 sequential POSTs → 200 ok with distinct order_id; DB rows confirmed with payment_id
func TestSoldOutIs409(t *testing.T)
func TestDeclineRestoresStock(t *testing.T)        // fakepay fail_prob 1 → 402 payment_failed; stock back to initial; order cancelled
func TestPaymentTimeoutIsUnknownOutcome(t *testing.T) // fakepay latency 300 ms, timeout_ms 100 → 402; after 400 ms fakepay snapshot has a captured payment for that order
func TestIdempotentReplay(t *testing.T)            // idempotency on: same key twice → identical body; one order row
func TestIdempotencyOffDuplicates(t *testing.T)    // off: same key twice → two orders with that key
func TestInFlightDuplicateWaits(t *testing.T)      // fakepay latency 200 ms; two concurrent same-key POSTs → both 200 with the same order_id
func TestErrorOutcomeIsNotReplayed(t *testing.T)   // idempotency on, db_timeout_ms 50, a second tx holds FOR UPDATE → 503 error; release; same key again → 200 ok (re-executed)
func TestClientAbortDoesNotStopWork(t *testing.T)  // app_time constant 100 ms; the client cancels after 10 ms; 300 ms later the order row is confirmed
func TestThreadQueueIsFIFO(t *testing.T)           // threads 1, app_time constant 50 ms, conditional_update, no payment, 3 concurrent → finish ≈ 50/100/150 ms (±25); a drain during the run shows queue_depth ≥ 1
func TestDBRetryOn40001(t *testing.T)              // naive + repeatable_read, retry max_attempts 3, 50 concurrent → drained retries_total > 0 and errors_total{code="40001"} > 0
func TestOptimisticConflictsReRun(t *testing.T)    // optimistic{max_retries 3}, stock 50, 50 concurrent → drained retries_total > 0; every response ok, sold_out or error/conflict; confirmed orders == 50 − final stock; no errors_total{code="conflict"}
func TestDrainUsesSharedIDs(t *testing.T)          // one ok → counters[`requests_total{box="checkout",outcome="ok"}`] == 1 and [`orders_confirmed_total{sku="sku-0"}`] == 1
func TestBadRequests(t *testing.T)                 // missing key, key with spaces, unknown body field, qty 0 → 400 code bad_request
```

- [ ] **Step 2:** Run `cd services && go test -tags integration ./internal/checkout/`. Expected: FAIL.
- [ ] **Step 3:** Implement. Format the fixture with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/real/checkout-config.json`.
- [ ] **Step 4:** Run `make go-test go-lint services-image` and `cd services && go test -race -tags integration ./...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Embedded sim data, design loading, service specs and Compose rendering

**Wave B — after Task 7 and P2a Task 12** (the preset, scenario and conformance files). No P2a code.

**Files:**
- Create: `cli/internal/stack/{service.go,compose.go,compose_test.go}`, `cli/internal/flashsale/{design.go,render.go,nginx.go,design_test.go,render_test.go}`, `cli/internal/flashsale/testdata/compose-preset1.golden.json`, `cli/internal/assets/{assets.go,assets_test.go}`, `cli/internal/assets/dist/README.md`
- Modify (shared root files): `Makefile` (target `cli-sims`, added to `.PHONY`; `go-test` depends on `cli-sims`), `.gitignore` (`cli/internal/assets/dist/*` and `!cli/internal/assets/dist/README.md`)

**Interfaces:**
- Consumes: `images.Table` (Task 1); the fixtures from Tasks 5 and 7; P2a's preset and scenario files (A2).
- Produces:

```go
// internal/assets  (//go:embed all:dist — "all:" keeps Next's _next/ directory). Moved here from Task 4 so the
// Go-only tasks need no Rust; the wasm and web builds arrive with Tasks 4 and 14.
func EngineWasm() ([]byte, error)    // dist/engine.wasm; missing → "engine.wasm is not built: run `make cli-wasm`"
func Web() (fs.FS, error)            // dist/web;  missing → "web UI is not built: run `make cli-web`"
func Sim(name string) (fs.FS, error) // dist/<name>; missing → "sim data for <name> is not built: run `make cli-sims`"
```

- Makefile `cli-sims`: copy `testdata/flashsale/{presets,scenarios}` → `cli/internal/assets/dist/flashsale/{presets,scenarios}`.

```go
// internal/stack — target-neutral service spec (P8 adds a Helm renderer over the same type)
type Service struct {
    Name, Box, Kind string // Box "" for infrastructure; Kind = box kind or "toxiproxy" | "otel-lgtm"
    Image           string
    DevImage        bool   // → pull_policy "never"
    Command         []string
    Env             map[string]string
    Ports           []int  // container ports, each published as "127.0.0.1::<port>"
    Health          *Health
    CPUs            float64 // 0 = no limit
    MemEstimateMiB  int
    DependsOn       map[string]string // service → "service_healthy" | "service_started"
    Files           []File            // rendered inline as Compose configs
    Volumes         []Volume
    Hardened        bool              // cap_drop [ALL] + security_opt [no-new-privileges:true]
}
type Health struct{ Test []string; IntervalS, TimeoutS, Retries int }
type File struct{ Target, Content string }
type Volume struct{ Name, Target string }
type Secrets struct {                                                     // 32 lowercase hex each
    PGSuper string `json:"pg_super"`
    PGApp   string `json:"pg_app"`
}
func NewSecrets() (Secrets, error)                                        // crypto/rand
func RenderCompose(project string, svcs []Service) ([]byte, error)       // error on duplicate Name
// internal/flashsale
const SimID = "flashsale"
type Box struct{ ID, Kind string; Raw json.RawMessage }
type Link struct{ From, To, Role string }
type Design struct{ Boxes []Box; Links []Link }
func ParseDesign(raw json.RawMessage) (Design, error)
func (d Design) IDsOfKind(kind string) []string
func (d Design) Unsupported() []string // one line per problem (exact texts below); empty = runs for real
type Preset struct{ Number int; ID string; Raw json.RawMessage } // ID = file stem, e.g. "01-naive-rmw" (P2a-11)
func ListPresets(sim fs.FS) ([]Preset, error)
func ResolveDesign(sim fs.FS, arg string) (id string, raw json.RawMessage, err error) // "1".."N" or "01".., the id, the slug after "NN-" ("naive-rmw"), or a file path (≤ 1 MiB; id "custom")
func ResolveScenario(sim fs.FS, arg string) (json.RawMessage, error)                // "" → alibaba-2012-mini; file stem or path
type RenderOptions struct{ Images images.Table; Secrets stack.Secrets; Observability bool }
func Services(d Design, o RenderOptions) ([]stack.Service, error)
func ProxyName(role, box string) string // "stock_store-pg"
```

- **`Unsupported()` texts (exact):**
  - `box <id>: kind <k> has no real-mode implementation yet (simulation only)` for a kind other than the five P2a kinds.
  - `design: real mode runs buyers → one load_balancer → one checkout → one postgres, with at most one payment box (simulation only)` when the design differs: Task 12 reads one database and targets one load balancer, and the real witnesses attribute events to one checkout and one stock store (ruling P6a-16). P2a's validation still runs first in the engine (Task 12).
- **Rendering rules (exact):**
  - **Compose top level:** `{"name", "services", "configs", "volumes"}`.
  - **Every service:**
    - `restart: "no"` and labels `dev.failcraft.sim`, `dev.failcraft.box`, `dev.failcraft.kind`;
    - ports as `"127.0.0.1::<p>"`;
    - healthcheck `{"test", "interval":"<n>s", "timeout":"<n>s", "retries"}`;
    - `depends_on` as `{svc:{"condition":…}}`;
    - `configs` as `[{"source":"<svc>-<i>","target"}]`, with the top-level `configs.<svc>-<i>.content` holding the file.
  - **Hardened services** (`checkout-*`, fakepay, nginx, toxiproxy) get `cap_drop: ["ALL"]`, `security_opt: ["no-new-privileges:true"]` and `stop_grace_period: "2s"`.
- **Per box kind:**

  | Box kind | Rendered as |
  | --- | --- |
  | `buyers` | No container: it is the generator. |
  | `postgres` (id P) | Service `P`, image `postgres`. Its `strategy` and `isolation` go into each checkout's `store` link, not into Postgres. Command `["postgres","-c","max_connections=<max_connections+3>","-c","superuser_reserved_connections=3"]`. Env `POSTGRES_USER=failcraft`, `POSTGRES_PASSWORD=<PGSuper>`, `POSTGRES_DB=failcraft`. Port 5432. Health `["CMD","pg_isready","-h","127.0.0.1","-U","failcraft","-d","failcraft"]` (1 s, 3 s, 120 retries; TCP, so it is not fooled by the init-time socket server). `cpus` = `cpu_cores`. Volume `P-data:/var/lib/postgresql` (the Postgres 18 layout). 256 MiB. |
  | `payment` (id Y) | Service `Y`, image `failcraft-services`, command `["/fakepay"]`, env `FAILCRAFT_CONFIG` (the fixture shape: the box's `latency` and `fail_prob`, with `error_prob` and `unknown_outcome_prob` 0). Port 8080. Health `["CMD","/fakepay","health"]` (1 s, 3 s, 60 retries). 32 MiB. |
  | `checkout` (id C) | Services `C-1`…`C-<replicas>`, command `["/checkout"]`. Env `FAILCRAFT_CONFIG` (the fixture shape; `payment.url = http://fc-toxiproxy:<payment proxy port>`) and `FAILCRAFT_DSN=postgres://failcraft_app:<PGApp>@fc-toxiproxy:<store proxy port>/failcraft?sslmode=disable`. Port 8080. Health `["CMD","/checkout","health"]`. Depends on the store (`service_healthy`), the payment box (`service_healthy`) and `fc-toxiproxy` (`service_started`). 64 MiB each. |
  | `load_balancer` (id L) | Service `L`, image `nginx`. Its file `/etc/nginx/nginx.conf` comes from `nginx.go` (below). Port 8080. Health `["CMD-SHELL","wget -q -O /dev/null http://127.0.0.1:8080/fc-health \|\| exit 1"]`. Depends on every checkout replica (`service_healthy`). 16 MiB. |
  | infra `fc-toxiproxy` | Image `toxiproxy`, command `["-host=0.0.0.0","-config=/config/toxiproxy.json"]`. The file holds a JSON array `[{"name":ProxyName(role,to),"listen":"0.0.0.0:<port>","upstream":"<to>:<5432\|8080>","enabled":true}]` for every `stock_store` and `payment_provider` link target. Ports: 15432+i and 18080+i, with i = index by sorted box ID. API port 8474 published. 32 MiB. |

  - `nginx.go` renders this config:
    - `events { worker_connections 4096; }`; `access_log off`;
    - `upstream checkout { <algo> server C-1:8080; …; keepalive 128; }`, where `<algo>` is nothing for `round_robin`, `least_conn;` for `least_conn`, and `random two least_conn;` for `p2c`;
    - `location = /fc-health { return 200; }`;
    - `location / { proxy_pass http://checkout; proxy_http_version 1.1; proxy_set_header Connection ""; proxy_read_timeout 120s; proxy_next_upstream off; proxy_ignore_client_abort on; }`. `proxy_ignore_client_abort on` keeps the upstream request alive when a buyer times out, so server-side work continues (P2a D3, A7).
  - Service names are the box IDs. A box ID equal to an infra name is an error. The image is `Resolve(name)`, and a `DevRef` sets `DevImage`.

- [ ] **Step 1: Write failing tests:**

```go
// internal/flashsale/render_test.go — sim data from os.DirFS("../../../testdata/flashsale")
func TestRenderPreset1Golden(t *testing.T)       // Services(preset 01) → RenderCompose("failcraft-flashsale") == testdata golden; UPDATE_GOLDENS=1 rewrites (fixed test Secrets)
func TestOnlyDesignBoxesStart(t *testing.T)      // design without a payment box → no fakepay service; checkout FAILCRAFT_CONFIG has "payment": null
func TestReplicasBecomeServices(t *testing.T)    // replicas 3 → checkout-1..3; nginx upstream has 3 servers
func TestLBAlgorithms(t *testing.T)
func TestNginxNeverRetriesPosts(t *testing.T)    // config contains "proxy_next_upstream off;" and "proxy_ignore_client_abort on;"
func TestPortsBindLoopbackOnly(t *testing.T)     // every compose port string has prefix "127.0.0.1::"
func TestImagesPinnedOrDev(t *testing.T)         // image contains "@sha256:" or (== dev ref and pull_policy == "never")
func TestPostgresTuning(t *testing.T)            // max_connections=<max+3>, superuser_reserved_connections=3, cpus == cpu_cores, volume target /var/lib/postgresql
func TestCheckoutGoesThroughToxiproxy(t *testing.T) // DSN host fc-toxiproxy:15432; payment url http://fc-toxiproxy:18080; toxiproxy JSON upstreams pg:5432 and pay:8080
func TestCheckoutConfigMatchesFixture(t *testing.T) // a test design with the fixture's values → FAILCRAFT_CONFIG semantically equals testdata/real/checkout-config.json
func TestFakepayConfigMatchesFixture(t *testing.T)
func TestHardening(t *testing.T)                 // hardened set has cap_drop [ALL] + no-new-privileges; postgres has neither
func TestInfraNameCollision(t *testing.T)        // box id "fc-toxiproxy" → error
// internal/flashsale/design_test.go
func TestUnsupportedKindIsSimulationOnly(t *testing.T) // kind "valkey" → the exact message above
func TestUnsupportedTopology(t *testing.T)       // presets 01–04 → empty; a second postgres box, or buyers → checkout without a load_balancer → the exact topology message
func TestResolveDesign(t *testing.T)             // "1" and "01" → id "01-naive-rmw"; "01-naive-rmw"; "naive-rmw"; a temp file path → id "custom"; "9" → error listing the available ids
// internal/stack/compose_test.go
func TestSecretsAreRandomHex(t *testing.T)       // 32 hex chars; two calls differ
func TestDuplicateServiceNames(t *testing.T)
// internal/assets/assets_test.go
func TestMissingAssetsNameTheMakeTarget(t *testing.T) // engineWasm/web/sim(fstest.MapFS{}) errors contain "make cli-wasm" / "make cli-web" / "make cli-sims" (unexported helpers take an fs.FS)
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/stack/ ./internal/flashsale/ ./internal/assets/`. Expected: FAIL.
- [ ] **Step 3:** Implement. Generate the golden with `UPDATE_GOLDENS=1`, then check it by running `docker compose -f cli/internal/flashsale/testdata/compose-preset1.golden.json config --quiet`. Expected: exit 0, which shows Compose accepts the JSON file.
- [ ] **Step 4:** Run `make go-test go-lint`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Docker facts, preflight and `doctor`

**Wave B — after Task 8.**

**Files:**
- Create: `cli/internal/docker/{docker.go,docker_test.go}`, `cli/internal/preflight/{preflight.go,preflight_test.go}`, `cli/cmd/failcraft/{doctor.go,doctor_test.go}`
- Modify: `cli/cmd/failcraft/app.go` (adds `docker docker.Client`; `newApp` sets `docker.Client{Exec: docker.SystemExec}`)

**Interfaces:**
- Consumes: `stack.Service`, `flashsale.Services`, `flashsale.ResolveDesign` and `assets.Sim` (Task 8); `images.Table`.
- Produces:

```go
// internal/docker
type Exec func(ctx context.Context, progress io.Writer, args ...string) (stdout []byte, err error) // progress != nil: stderr streams there
func SystemExec(ctx context.Context, progress io.Writer, args ...string) ([]byte, error)          // exec.CommandContext("docker", args...) — argv only, never a shell; stderr text in the error
var ErrNoDocker = errors.New("docker CLI not found")
type Client struct{ Exec Exec }
type Info struct{ ServerVersion string; NCPU int; MemTotal int64; Architecture, OperatingSystem, OSType string } // docker info JSON names
func (c Client) Info(ctx context.Context) (Info, error)              // docker info --format '{{json .}}'
func (c Client) ComposeVersion(ctx context.Context) (string, error)  // docker compose version --short, leading "v" trimmed
func (c Client) ImagePresent(ctx context.Context, ref string) (bool, error) // docker image inspect --format '{{.Id}}'; "No such image" → false, nil
func (c Client) MemInUse(ctx context.Context, excludePrefix string) (int64, error) // docker stats --no-stream --format '{{json .}}'; sums MemUsage (B/KiB/MiB/GiB) of names without the prefix
func Platform(i Info) string // aarch64|arm64 → "linux/arm64"; x86_64|amd64 → "linux/amd64"
// internal/preflight
const MinCompose = "2.23.1"
const HeadroomMiB = 1024 // CLI + generator + Docker VM overhead; replaced by measurement in Task 17
type Level int
const ( OK Level = iota; Warn; Refuse )
type Item struct{ Check, Detail, Hint string; Level Level }
type Report struct{ Items []Item; DownloadBytes int64; MemMiB int; CPUs float64 }
type Facts struct{ Info docker.Info; DockerErr error; Compose string; ComposeErr error; Present map[string]bool; MemInUse int64; UIPortErr error }
func Gather(ctx context.Context, c docker.Client, svcs []stack.Service, project string, uiPort int) Facts // uiPort 0 = not checked
func Evaluate(f Facts, svcs []stack.Service, imgs images.Table) Report
func (r Report) Refused() bool
func (r Report) Print(w io.Writer) // one line per item: "✓|!|✗ <check>: <detail>" + indented hint; then services, download size, RAM, CPU
func Confirm(in io.Reader, out io.Writer, prompt string) (bool, error) // "y"/"yes" (any case) → true; anything else or EOF → false
```

- **Evaluation rules:**

  | Condition | Level | Message or hint |
  | --- | --- | --- |
  | `DockerErr` is `ErrNoDocker` | Refuse | macOS: "install Docker Desktop, OrbStack, Colima or Rancher Desktop"; Linux: "install Docker Engine" |
  | Any other `DockerErr` | Refuse | macOS: "start Docker Desktop/OrbStack/Colima"; Linux: "sudo systemctl start docker (or join the docker group)" |
  | Compose missing, or older than `MinCompose` (numeric semver compare) | Refuse | "install the Docker Compose plugin ≥ 2.23.1" |
  | MemMiB + HeadroomMiB > MemTotal | Refuse | |
  | MemMiB + HeadroomMiB > MemTotal − MemInUse | Warn | |
  | ΣCPUs > NCPU | Warn | |
  | Pinned image present | — | adds 0 bytes |
  | Pinned image missing | — | adds `Sizes[Platform]` to the download size |
  | No size for this platform | Refuse | "image X has no <platform> build" |
  | Dev image missing | Refuse | "build it: make services-image" |
  | `UIPortErr` set | Refuse | |

- `failcraft doctor [sim] [--design N]` (default design `1`):
  - Renders the services, gathers the facts, evaluates and prints.
  - Returns `exitError{2}` if the report refuses.

- [ ] **Step 1: Write failing tests:**

```go
// internal/docker/docker_test.go — fake Exec records argv and returns canned output
func TestInfoParsesDockerJSON(t *testing.T)
func TestImagePresentFalseOnNoSuchImage(t *testing.T)
func TestMemInUseParsesUnitsAndExcludesPrefix(t *testing.T) // "1.5GiB / 7.6GiB" + "512MiB / …" + "800KiB / …"; names with the prefix ignored
func TestPlatform(t *testing.T)
func TestExecUsesArgvNotShell(t *testing.T)                 // SystemExec with a missing docker on PATH → ErrNoDocker
// internal/preflight/preflight_test.go
func TestDockerMissingRefusesWithHint(t *testing.T)
func TestDaemonDownRefuses(t *testing.T)
func TestComposeVersionGate(t *testing.T)   // "2.20.0" Refuse; "2.23.1" OK; "5.5.0" OK; "" Refuse
func TestMemoryThresholds(t *testing.T)     // MemTotal 4 GiB, estimate 3.5 GiB → Refuse; MemTotal 16 GiB, in use 13 GiB, estimate 2 GiB → Warn
func TestDownloadCountsMissingOnly(t *testing.T)
func TestMissingDevImageRefuses(t *testing.T)
func TestConfirm(t *testing.T)              // "y\n" true; "YES\n" true; "\n" false; "" false
// cmd/failcraft/doctor_test.go
func TestDoctorRefusalExits2(t *testing.T)  // fake Exec → ErrNoDocker: run(["doctor"]) == 2 and output contains the install hint
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/docker/ ./internal/preflight/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint`. Then run `cd cli && go run ./cmd/failcraft doctor` with Docker running. Expected: PASS, and a report with no ✗ (the dev image is present from Task 5).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Stack lifecycle: `up`, `down`, `prune`, `list`

**Wave B — after Task 9.** Go only: the engine check in `up` arrives with Task 12, when the WASI engine exists.

**Files:**
- Create: `cli/internal/stack/{state.go,state_test.go}`, `cli/internal/flashsale/db.go`, `cli/cmd/failcraft/{up.go,down.go,prune.go,list.go,lifecycle_test.go,lifecycle_integration_test.go}`
- Modify: `cli/internal/docker/docker.go` (+ tests)

**Interfaces:**
- Consumes: Tasks 8 and 9; the migration from Task 6 (embedded by `db.go`).
- Produces:

```go
// internal/stack
type State struct {
    Sim, DesignID, Project string
    Design        json.RawMessage
    Secrets       Secrets
    Observability bool
    CreatedAt     time.Time
}
var ErrNoStack = errors.New("no stack is up")
func Home() (string, error)                    // $FAILCRAFT_HOME, else os.UserConfigDir()/failcraft; MkdirAll 0700
func ProjectName(sim string) (string, error)   // $FAILCRAFT_PROJECT, else "failcraft-"+sim; must match ^[a-z0-9][a-z0-9_-]{0,62}$
func SaveState(home string, s State) error     // stacks/<sim>/stack.json, 0600, temp file + rename
func LoadState(home, sim string) (State, error) // missing → wraps ErrNoStack
func RemoveState(home, sim string) error
func ComposePath(home, sim string) string      // stacks/<sim>/compose.json (written 0600: it holds passwords)
func Endpoints(cs []docker.Container) map[string]map[int]string // service → container port → "127.0.0.1:<published>"
// internal/docker (added)
type Publisher struct{ URL string; TargetPort, PublishedPort int; Protocol string }
type Container struct{ Service, State, Health string; Publishers []Publisher }
func (c Client) ComposeUp(ctx context.Context, project, file string, progress io.Writer) error // up -d --wait --wait-timeout 300 --remove-orphans
func (c Client) ComposeDown(ctx context.Context, project string, volumes bool) error         // -p <project> down --remove-orphans [-v]; needs no file
func (c Client) ComposePs(ctx context.Context, project string) ([]Container, error)          // ps -a --format json; accepts JSON lines or one array
func (c Client) ImageRemove(ctx context.Context, ref string) error
// internal/flashsale (added)
func SuperDSN(hostport, password string) string // postgres://failcraft:<pw>@<hostport>/failcraft?sslmode=disable
func Migrate(ctx context.Context, superDSN, appPassword string) error
```

- `Migrate`:
  - Retries the connection for up to 10 s.
  - Creates `failcraft_app` (`LOGIN PASSWORD '<hex>'`) if it is missing. The password is hex, so the one interpolated literal cannot inject.
  - Then runs the embedded `migrations/001_init.sql`.
- **`failcraft up <sim> [--design N] [--yes] [--no-ui] [--observability] [--target docker]`.** Only `docker` is accepted in P6a; `k8s` gives "the Kubernetes target arrives with P8". Steps:
  1. Resolve the design (default `1`). If `Unsupported()` is not empty, refuse with each line. This check comes first because, until P2b, the engine would reject an unknown kind with a schema error instead.
  2. (Task 12 inserts the engine validation here.)
  3. Reuse the secrets from the existing state, or create new ones.
  4. Render the services, then gather, evaluate and print the preflight report. If it refuses → `exitError{2}`.
  5. Ask for confirmation. If stdin is not interactive and `--yes` is missing → `exitError{2}` with "pass --yes to confirm non-interactively".
  6. Write `compose.json` and the state.
  7. Run `ComposeUp`, streaming its output to `errOut`.
  8. Read the endpoints, then run `Migrate`. An authentication failure gives the hint "the data volume predates this state: run `failcraft down --purge`".
  9. Print the endpoints, with no passwords.

  Until Task 14, `--no-ui` is the only behaviour.
- **`failcraft down [sim] [--purge] [--yes]`:**
  - Calls `ComposeDown(project, purge)` even when there is no state file.
  - `--purge` asks for confirmation ("delete all flashsale data?") unless `--yes`, then removes the state. Run files are kept.
- **`failcraft prune [--yes]`:**
  - Lists the table images (refs and dev refs) that are present, asks for confirmation, then removes each.
  - When one image fails (for example, still in use), it reports the error and continues.
- **`failcraft list`** prints these sections:
  - `SIMS`: the sims this CLI runs for real (`flashsale.SimID`);
  - `DESIGNS`: number, ID, and `real` or `simulation only (<the Unsupported() reasons>)`;
  - `STACK`: design, age, and healthy/total from `ComposePs`.

- [ ] **Step 1: Write failing tests:**

```go
// internal/stack/state_test.go
func TestStateFilesArePrivate(t *testing.T)     // stack.json mode 0600, directory 0700
func TestLoadStateMissingIsErrNoStack(t *testing.T)
func TestProjectNameValidation(t *testing.T)    // FAILCRAFT_PROJECT "Bad Name;rm" → error; "failcraft-it" OK
func TestEndpoints(t *testing.T)
// internal/docker (added)
func TestComposePsParsesLinesAndArray(t *testing.T)
func TestComposeDownVolumesFlag(t *testing.T)   // argv has "-v" only when volumes == true
// cmd/failcraft/lifecycle_test.go — fake Exec
func TestUpRefusesNonInteractiveWithoutYes(t *testing.T) // exit 2, nothing written
func TestUpReusesSecrets(t *testing.T)
func TestUpRejectsSimulationOnlyDesign(t *testing.T)     // design file with a "valkey" box → error lists the box; nothing written, no docker call
func TestDownWorksWithoutState(t *testing.T)             // ComposeDown called with the project name
// cmd/failcraft/lifecycle_integration_test.go (integration; FAILCRAFT_HOME = t.TempDir(), FAILCRAFT_PROJECT = failcraft-it)
func TestUpDownLifecycle(t *testing.T) // up flashsale --design 1 --yes --no-ui → ComposePs all running, healthy where a healthcheck exists;
    // failcraft_app connects to the published Postgres port and SELECTs from skus; a second up exits 0;
    // down --purge --yes → `docker volume ls --filter label=com.docker.compose.project=failcraft-it` empty; state file gone
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/stack/ ./internal/docker/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint` and `cd cli && go test -race -tags integration ./cmd/failcraft/ -run Lifecycle`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Open-model traffic generator

**Wave D — after Task 4.**

**Files:**
- Create: `cli/internal/loadgen/{loadgen.go,classify.go,loadgen_test.go}`

**Interfaces:**
- Consumes: `engine.BuyerPlan` and `engine.LedgerEntry` (Task 4).
- Produces:

```go
type Config struct {
    Target        string        // http://127.0.0.1:<lb port>
    MaxLag        time.Duration // default 50 ms
    ClientTimeout time.Duration // the buyers' timeout: Execute sets it from BuyerSchedule.timeout_ns (scenario buyers.timeout_ms, P2a D3)
    MaxInFlight   int           // default 20000
    Lookahead     time.Duration // default 200 ms: buyer goroutines start this early
    End           time.Duration // the request's duration; attempts intended at or after End are skipped, as in the model
}
type Observer func(engine.LedgerEntry) // called concurrently, once per completed request
type Result struct{ Ledger []engine.LedgerEntry; Planned, Sent, SkippedAfterEnd int; MaxLag time.Duration }
var ErrBehind = errors.New("traffic generator fell behind schedule")
var ErrOverload = errors.New("too many requests in flight")
func Run(ctx context.Context, plans []engine.BuyerPlan, cfg Config, t0 time.Time, obs Observer) (Result, error)
func Classify(status int, body []byte, err error) (outcome, code string)
```

- **Algorithm:**
  - **Feeder.** One feeder walks the plans in `send_ns` order and starts each buyer's goroutine at `t0 + send_ns − Lookahead`.
  - **Buyer attempts:**
    - Attempt 0 is intended at `send_ns`.
    - After an `error` or `timeout`, attempt `n` (n ≥ 1, n ≤ `len(retry_backoff_ns)`) is intended at the previous `done_ns + retry_backoff_ns[n−1]`, with the same key (P2a D3).
    - `ok`, `sold_out`, `limit_exceeded` and `payment_failed` stop the buyer.
  - **Double click.** If `double_click_ns` is set, an extra request of kind `double_click` with the same key is sent at that time. It never retries (A7).
  - **Lag check.** For each send: sleep until the intended time, then `lag = now − intended`. If `lag > MaxLag`, cancel the run with `fmt.Errorf("%w: request %d late by %s (limit %s)", ErrBehind, …)`.
  - **In-flight limit.** If the in-flight count would exceed `MaxInFlight` → `ErrOverload`.
  - **Request IDs.** `req` comes from an atomic counter starting at 1.
  - **Ledger.** Entries are appended under a mutex, and `obs` is called after each append.
  - **HTTP request:**
    - `POST {Target}/checkout` with headers `Idempotency-Key`, `X-Request-Id`, `X-Attempt` and `Content-Type: application/json`, and body `{"buyer","sku","qty":1}`.
    - The transport uses `MaxIdleConnsPerHost: 4096`, `ForceAttemptHTTP2: false` and `DisableCompression: true`, and the client timeout is `ClientTimeout`.
    - `intended_ns`, `sent_ns` and `done_ns` are relative to `t0` and come from the monotonic clock.
- **`Classify`:**

  | Response | Outcome | Code |
  | --- | --- | --- |
  | 200 with `ok` | `ok` | |
  | 409 with `sold_out` or `limit_exceeded` | that outcome | |
  | 402 | `payment_failed` | |
  | 5xx | `error` | the body's code, else `http_<status>` |
  | Timeout error | `timeout` | `client_timeout` |
  | Other transport error | `error` | `connection` |
  | Anything else | `error` | `unexpected_<status>` |

- [ ] **Step 1: Write failing tests** (an `httptest.Server` acts as checkout):

```go
func TestSendsEveryPlannedRequestOnSchedule(t *testing.T) // 100 plans over 200 ms, 10 with double clicks → 110 entries; |sent−intended| < 10 ms; one entry per (buyer, kind)
func TestStalledServerDoesNotDelaySends(t *testing.T)     // the server blocks the first request 300 ms; later entries still |sent−intended| < 10 ms; the first latency (done−intended) ≥ 300 ms
func TestRetriesOnErrorNotOnSoldOut(t *testing.T)         // buyer 1 gets 503 then 200 → 2 entries, the 2nd intended == 1st done + backoff[0]; buyer 2 gets 409 sold_out → 1 entry
func TestDoubleClickUsesSameKeyAndNeverRetries(t *testing.T)
func TestFailsWhenBehind(t *testing.T)                    // t0 = now − 1 s with send_ns 0 → errors.Is(err, ErrBehind); the message names the request and the lag
func TestOverloadIsAnErrorNotADrop(t *testing.T)          // server blocks all; MaxInFlight 10; 20 plans → errors.Is(err, ErrOverload)
func TestClientTimeoutRecorded(t *testing.T)              // server hangs; ClientTimeout 100 ms → outcome timeout, code client_timeout
func TestSkipsAttemptsAfterEnd(t *testing.T)              // End 50 ms, a retry intended at 80 ms → not sent; SkippedAfterEnd == 1
func TestClassify(t *testing.T)                           // every row of the table
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/loadgen/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Real-run orchestration, metrics, run files, `run` and `export`

**Wave D — after Task 11.**

**Files:**
- Create: `cli/internal/run/{run.go,collector.go,metrics.go,runfile.go}` with tests `collector_test.go`, `metrics_test.go`, `runfile_test.go`; `cli/cmd/failcraft/{run.go,export.go,run_integration_test.go}`
- Modify: `cli/internal/flashsale/db.go`, `cli/cmd/failcraft/list.go` (adds the `RUNS` section: the latest 5, with check statuses), `cli/cmd/failcraft/app.go` (adds `engine func(context.Context) (*engine.Engine, error)`, a lazy singleton built from `assets.EngineWasm`), `cli/cmd/failcraft/up.go` (inserts step 2: validate the design through the engine with `run.BuildRequest(design, default scenario, "000000000000002a", 10000)` and `Engine.Validate`, refusing with the engine's message before anything is rendered or started)

**Interfaces:**
- Consumes: Tasks 4, 8, 10 and 11.
- Produces:

```go
// internal/run
type Endpoints struct{ LB string; Checkouts []string; Fakepay string } // base URLs; Fakepay "" when there is no payment box
type Deps struct {
    Engine    *engine.Engine
    DB        *pgx.Conn          // superuser, direct to the published Postgres port (not through Toxiproxy)
    Endpoints Endpoints
    Design    flashsale.Design
    Env       engine.Environment
    HTTP      *http.Client
}
type Options struct{ Request []byte; Gen loadgen.Config }
type Publisher func(updates []json.RawMessage)
var ErrBusy = errors.New("another run is in progress on this stack")
func Execute(ctx context.Context, d Deps, o Options, pub Publisher) (engine.RunFile, []engine.LedgerEntry, error)
func BuildRequest(design, scenario json.RawMessage, seed string, durationMS uint64) ([]byte, error) // schema_version 1, sim flashsale, engine exact, options bucket_ms 100, max_events 50000000
func RealMetricIDs(d flashsale.Design, skus []string) []string // concrete IDs: outcome and code labels expanded over the A6 vocabulary
func Progress(nowNs, events uint64) json.RawMessage // + Metrics(buckets), Done(summary), Error(msg): RunUpdate JSON
// runfile.go
type Meta struct{ ID string; Created time.Time; Design string; Checks map[string]string }
func ID(t time.Time, designID, seed string) string // "20061102T150405Z-<design>-<seed>"
func Save(home string, rf engine.RunFile, ledger []engine.LedgerEntry, designID string) (id string, err error) // runs/<id>/{run.json.gz, ledger.jsonl.gz}, 0600
func List(home string) ([]Meta, error) // newest first
func Open(home, id string) ([]byte, error) // id must match ^[0-9]{8}T[0-9]{6}Z-[a-z0-9-]{1,40}-[0-9a-f]{16}$; read through os.OpenRoot(runs dir)
// internal/flashsale (added)
func ResetForRun(ctx context.Context, conn *pgx.Conn, scenario json.RawMessage) error // TRUNCATE orders, idempotency_keys RESTART IDENTITY; DELETE FROM skus; INSERT scenario skus (stock = stock_initial, version 0)
func Snapshot(ctx context.Context, conn *pgx.Conn, t0 time.Time, offset time.Duration) (engine.DbSnapshot, error) // timestamps → ns since t0 (offset-corrected)
func Gauges(ctx context.Context, conn *pgx.Conn, storeBox string) (map[string]float64, error)
func ClockOffset(ctx context.Context, conn *pgx.Conn) (time.Duration, error) // DB clock − host clock at the midpoint of the round trip
```

- **`Gauges` returns:**
  - per SKU: `stock_remaining{sku}` = stock; `stock_true{sku}` = stock_initial − non-cancelled qty; `oversold_units{sku}` = max(0, confirmed qty − stock_initial);
  - per store: `db_connections{box=<store>}` = the `pg_stat_activity` rows with `usename='failcraft_app'`.
- **`Execute` steps (exact):**
  1. **Lock.** `SELECT pg_try_advisory_lock(727274)`; false → `ErrBusy`. Unlock in a `defer`. If the CLI dies, the lock dies with the connection.
  2. **Schedule.** `Engine.Schedule(o.Request)`. More than 200,000 plans → error. Set `o.Gen.ClientTimeout = schedule.TimeoutNs` (the buyers' timeout) and `o.Gen.End = duration_ms`.
  3. **Reset.**
     - `ResetForRun`.
     - `POST /admin/reset {"seed"}` to every checkout and to fakepay.
     - `ClockOffset`.
  4. **Start.**
     - `t0 = now + 100 ms`.
     - Start the collector, ticking every `bucket_ms` from `t0`.
     - Run `loadgen.Run` with `obs = collector.observe`.
  5. **Settle.**
     - Poll fakepay `/admin/snapshot` every 100 ms until `inflight == 0`, for at most 30 s. Skip this when `Endpoints.Fakepay == ""`; `payments` is then empty.
     - Then run the final tick, which closes the last partial bucket at `end = now − t0`.
  6. **Summary.**
     - Take the `Snapshot`, plus the fakepay payments mapped to `PaymentRecord` (`created_ns = created_unix_ns − t0 − offset`).
     - Build `RealRunInput{request, duration_ns: end, buckets, ledger, db, payments}` and call `Engine.RealSummary`.
  7. **Run file.**
     - `RunFile{schema_version 1, mode "real", request, summary, buckets, environment: d.Env, ledger_summary}`.
     - The ledger summary holds planned, sent, skipped, outcome counts, max lag and the overall latency `HistSummary`.
     - Publish `Done` and return.

  Errors:
  - `ErrBehind` or `ErrOverload` → publish `Error` and return the error. No run file is written.
  - Context cancelled → publish `Error("cancelled")` and return `ctx.Err()`.
- **Collector:**
  - It records `requests_total{box=<buyers>,outcome}` and `latency_ns{box=<buyers>}` (from `intended_ns` to `done_ns`) by completion time. The histograms are HDR from 1 ns to 60 s, 3 significant figures; percentiles come from `ValueAtQuantile(50/95/99)` in percent.
  - At each tick:
    - drain every checkout with a 50 ms timeout per call;
    - sum the counters, sum the gauges, and merge the decoded histograms;
    - call `Gauges` with a 50 ms timeout; on a timeout, keep the last values.
  - Bucket inclusion follows engine-core: counters and histograms appear only if touched in the bucket, and gauges carry forward.
  - Then publish `Progress(now, completed)` and `Metrics([bucket])`.
- **`RealMetricIDs`.** With `B` the buyers box, `C` the checkout box and `P` the postgres box (one each, Task 8), and `*` expanded over A6's outcome and code lists:
  - `requests_total{box=B,outcome=*}` and `latency_ns{box=B}`;
  - `requests_total{box=C,outcome=*}`, `errors_total{box=C,code=*}`, `retries_total{box=C}`, `pool_wait_ns{box=C}` and `queue_depth{box=C}`;
  - `db_connections{box=P}`;
  - per SKU: `orders_confirmed_total{sku}`, `stock_remaining{sku}`, `stock_true{sku}` and `oversold_units{sku}`.
- **`failcraft run [sim] [--scenario S] [--seed HEX] [--duration-ms 10000] [--max-lag 50ms] [--json]`:** (no `--client-timeout`: the client timeout is buyer behaviour, set by the scenario's `buyers.timeout_ms`, ruling P6a-12)
  - Builds `Deps` from the state and `ComposePs`.
  - While running, prints a progress line every 500 ms to `errOut`: `t=1.2s  sent 1234/2000  ok 480  sold_out 300  errors 12  p99 230ms`.
  - At the end, prints the checks table (check, status, value, plus the estimate label and the first witness) and the run-file path. With `--json`, it prints the `RunFile` JSON to stdout instead.
  - `ErrBehind` or `ErrOverload` → `exitError{3}`. No stack → "no stack is up: run `failcraft up flashsale`".
- **`failcraft export [run-id|latest] [-o file]`:** writes the `run.json.gz` bytes. The default file name is `./<id>.failcraft-run.json.gz`.

- [ ] **Step 1: Write failing tests:**

```go
// internal/run/metrics_test.go
func TestRealMetricsMatchModel(t *testing.T) // Engine.Run(default scenario, 10 s) for presets 01–04 plus preset 01 with /boxes/3/isolation = repeatable_read
    // (the only one that emits errors_total); union of the model IDs over every bucket. For every RealMetricIDs entry, the union has an ID with the
    // same name, label keys and fixed label values (box, sku); every outcome/code value is in P2a Task 11's lists (A6)
// internal/run/collector_test.go — fake checkout drain servers + synthetic observations
func TestBucketsTileTheRun(t *testing.T)            // 5 ticks → contiguous [k·b, (k+1)·b); the last ends at the run end
func TestCountersWhenTouchedGaugesCarry(t *testing.T)
func TestHistogramsMergeAcrossReplicas(t *testing.T) // two replicas' encoded HDRs → merged p99 equals the p99 of their union
func TestRealRunInputMatchesFixture(t *testing.T)   // Go values equal to testdata/real/real-run-input.json marshal to semantically equal JSON
// internal/run/runfile_test.go
func TestRunFileRoundTrip(t *testing.T)   // Save → List shows Meta (checks map) → Open gunzips to the same RunFile; files 0600
func TestOpenRejectsBadIDs(t *testing.T)  // "../x", "a/b", "", 200 chars, a symlink planted to /etc → error; nothing outside runs/ is read
func TestBuildRequest(t *testing.T)
// cmd/failcraft/lifecycle_test.go (added) — fake Exec
func TestUpRejectsInvalidDesignViaEngine(t *testing.T) // design file with checkout replicas 0 → error "checkout: replicas must be > 0"; nothing written, no docker call
// cmd/failcraft/run_integration_test.go (integration; up preset 04 once per test via a helper, down --purge in Cleanup)
func TestRunTwiceStartsClean(t *testing.T)     // preset 04 (idempotency is already on); run --json twice, same seed → equal ledger_summary.planned;
    // oversold pass both; Σorders_confirmed_total equal and > 0 (stale idempotency keys or fakepay entries would replay run 1 and confirm 0 new orders)
func TestRunFailsWhenBehind(t *testing.T)      // run --max-lag 1ns → exit 3; stderr contains "fell behind"; no new runs/ directory
func TestConcurrentRunIsRejected(t *testing.T) // hold pg_advisory_lock(727274) on another connection → run fails with ErrBusy's text
func TestCancelledRunReleasesLock(t *testing.T) // cancel Execute after 500 ms → context.Canceled; an immediate second Execute succeeds; no run file from the first
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/run/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint` and `cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'Run|Cancel|Concurrent'`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Faults: Toxiproxy and Docker

**Wave D — after Task 12.**

**Files:**
- Create: `cli/internal/faults/{faults.go,toxiproxy.go,faults_test.go,toxiproxy_test.go}`
- Modify: `cli/internal/docker/docker.go` (adds pause, unpause, kill, start), `cli/internal/run/run.go` (adds `Deps.Faults *faults.Executor` and `Options.Faults []faults.Fault`, runs the executor from `t0`, calls `Cleanup` at the end, and fills `ledger_summary.faults`), `cli/cmd/failcraft/run.go` (`--faults file.json`), `cli/cmd/failcraft/run_integration_test.go`

**Interfaces:**
- Produces:

```go
type Fault struct { // A11
    AtMS       uint64 `json:"at_ms"`
    Role       string `json:"role"`        // stock_store | payment_provider (P6a)
    Kind       string `json:"kind"`        // latency | down (network, Toxiproxy) · pause | kill | restart (container, Docker)
    DurationMS uint64 `json:"duration_ms,omitempty"` // required > 0 for latency/down/pause; kill: 0 → start again at Cleanup
    LatencyMS  uint32 `json:"latency_ms,omitempty"`  // required > 0 for latency
    JitterMS   uint32 `json:"jitter_ms,omitempty"`
}
type Target struct{ Proxies, Services []string }
func TargetsFor(d flashsale.Design) map[string]Target // role → ProxyName(role, to) / service `to`, for every link with that role
func Load(path string) ([]Fault, error)               // JSON array, strict, ≤ 100 entries, file ≤ 1 MiB
func Validate(fs []Fault, targets map[string]Target) error // "fault <i>: <reason>"
type Executor struct{ Toxi *Toxiproxy; Docker docker.Client; Project string; Targets map[string]Target }
func (x *Executor) Run(ctx context.Context, t0 time.Time, fs []Fault) []engine.AppliedFault // one entry per action (apply and revert); on ctx done, reverts what is outstanding before returning
func (x *Executor) Cleanup(ctx context.Context) error // Toxiproxy POST /reset + compose unpause + compose start for every target service
type Toxiproxy struct{ Base string; HTTP *http.Client }
func (t *Toxiproxy) AddLatency(ctx context.Context, proxy string, latencyMS, jitterMS uint32) (toxic string, err error) // POST /proxies/{p}/toxics {"name","type":"latency","stream":"downstream","toxicity":1,"attributes":{"latency","jitter"}}
func (t *Toxiproxy) RemoveToxic(ctx context.Context, proxy, toxic string) error // DELETE /proxies/{p}/toxics/{toxic}
func (t *Toxiproxy) SetEnabled(ctx context.Context, proxy string, enabled bool) error // POST /proxies/{p} {"enabled":bool}
func (t *Toxiproxy) Reset(ctx context.Context) error // POST /reset
// internal/docker (added): ComposePause, ComposeUnpause, ComposeKill (-s SIGKILL), ComposeStart(ctx, project string, services ...string) error
```

- Revert actions: `latency` → remove the toxic; `down` → enable the proxy again; `pause` → unpause; `kill` with a duration → start; `restart` → none.
- The API body (Task 14) and `--faults` both use this type. P6b switches the source to `Scenario.faults` (A11).

- [ ] **Step 1: Write failing tests:**

```go
// toxiproxy_test.go — httptest records method, path and JSON body
func TestToxiproxyRequests(t *testing.T) // AddLatency, RemoveToxic, SetEnabled, Reset send exactly the documented requests; non-2xx → error with the body text
// faults_test.go — fake Toxiproxy (httptest) + fake docker Exec recording argv with timestamps
func TestPauseAppliesAndReverts(t *testing.T) // pause at 50 ms for 100 ms → "compose … pause pg" at ≈50 ms and "unpause pg" at ≈150 ms (±40 ms); 2 AppliedFault, no errors
func TestCancelRevertsOutstanding(t *testing.T) // cancel at 80 ms → unpause recorded at once; Run returns within 100 ms
func TestValidate(t *testing.T) // role "cache" → "fault 0: role cache has no real-mode target"; latency without latency_ms; pause without duration; 101 faults → error
func TestTargetsFor(t *testing.T) // preset 01 → stock_store {Proxies ["stock_store-pg"], Services ["pg"]}, payment_provider likewise
// run_integration_test.go (added)
func TestPauseStockStoreDuringRun(t *testing.T) // preset 4, faults [{at_ms 500, stock_store, pause, 1000}] → the run completes;
    // ≥1 ledger entry with done−intended ≥ 900 ms or outcome timeout/error; ledger_summary.faults has pause + unpause without error;
    // afterwards ComposePs shows pg running (not paused)
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/faults/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint` and `cd cli && go test -race -tags integration ./cmd/failcraft/ -run Pause`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Local API, embedded UI and `ui`

**Wave D — after Task 13.**

**Files:**
- Create: `cli/internal/server/{server.go,auth.go,hub.go,server_test.go}`, `cli/cmd/failcraft/{ui.go,browser.go,ui_test.go}`
- Modify: `cli/cmd/failcraft/up.go` (serves the UI after `up` unless `--no-ui`; adds `--no-open`, `--ui-port` and `--dev-ui`)

**Interfaces:**
- Consumes: `run.Execute`, `run.Publisher`, `run.Meta`, `run.List`, `run.Open`, `run.Save` (Task 12); `faults.Fault` (Task 13); `assets.Web` (Task 8) and `make cli-web` (Task 4).
- Produces:

```go
type ServiceView struct{ Name, Box, Kind, State, Health string }                    // json: name, box, kind, state, health
type StackView struct{ Sim, DesignID, Project string; Services []ServiceView; DefaultRequest json.RawMessage } // json: sim, design_id, project, services, default_request
type RunFunc func(ctx context.Context, request []byte, fs []faults.Fault, pub run.Publisher) error // runs synchronously and saves the run file
type Options struct {
    Port        int
    Token, CSRF string
    Static      fs.FS    // embedded export; exactly one of Static / DevUI
    DevUI       *url.URL // must be http on 127.0.0.1, ::1 or localhost
    CLIVersion  string
    Engine      engine.EngineInfo
    Stack       func(ctx context.Context) (*StackView, error) // nil view → "stack": null
    Run         RunFunc
    Runs        func() ([]run.Meta, error)
    OpenRun     func(id string) ([]byte, error)
}
func Listen(port int) (net.Listener, int, error) // "127.0.0.1:<port>"; 0 = random
func New(o Options) (http.Handler, error)
func NewSecret() (string, error)                 // 32 bytes from crypto/rand, base64.RawURLEncoding
func CookieName(port int) string                 // "failcraft_session_<port>" (cookies are not port-scoped)
// cmd/failcraft/browser.go
func browserArgv(goos, url string) []string      // darwin: open URL; linux: xdg-open URL; windows: rundll32 url.dll,FileProtocolHandler URL
```

- **Middleware**, in this order:
  1. **Security headers** on every response: `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`, `Content-Security-Policy: frame-ancestors 'none'`. `/api/*` also gets `Cache-Control: no-store`.
  2. **Host check.** `Host` must be exactly `127.0.0.1:<port>` or `localhost:<port>`; otherwise 403.
  3. **Auth:**
     - A `GET` with a `token` query parameter: constant-time compare. If it matches, set `<CookieName>=<token>; Path=/; HttpOnly; SameSite=Strict` and 303-redirect to the same path without the query. If not, 401.
     - Otherwise the cookie must match (constant-time). If not, 401 with the plain text "Open the URL printed by `failcraft up` or `failcraft ui`."
  4. **Cross-origin protection.** For unsafe methods, `http.NewCrossOriginProtection().Handler`.
  5. **CSRF header.** For unsafe methods, `X-Failcraft-CSRF` must equal `CSRF` (constant-time); otherwise 403.
  6. **Routes.**

  The server never sets an `Access-Control-*` header.
- **Routes:**

  | Route | Behaviour |
  | --- | --- |
  | `GET /api/session` | `{"csrf","cli_version","engine","stack"}` |
  | `POST /api/runs` | Body `{"request":RunRequest,"faults"?:[Fault]}`, at most 1 MiB, strict. `request.params.design` must equal the stack design (canonical JSON), else 409. Another run active → 409. Returns 202 `{"id"}`. |
  | `GET /api/runs/{id}/events` | SSE: `event: updates\ndata: <JSON array of RunUpdate>\n\n`. Replays the run's whole history, then streams live. A `: ping` comment every 15 s. Ends after the batch containing `done` or `error`. Uses `http.NewResponseController(w).SetWriteDeadline(time.Time{})`. |
  | `POST /api/runs/{id}/cancel` | 202 |
  | `GET /api/runs` | `[Meta]` |
  | `GET /api/runs/{id}/file` | `application/gzip`, `Content-Disposition: attachment; filename="<id>.failcraft-run.json.gz"`. A bad ID → 404. |
  | everything else | `http.FileServerFS(Static)`, or a `httputil.ReverseProxy` to `DevUI` (which also carries the websocket upgrade for HMR) |

- **The hub** keeps one active run plus the last 10 runs' update histories in memory.
- **`failcraft ui [sim] [--no-open] [--ui-port N] [--dev-ui URL]`:**
  - Needs the stack state (otherwise the `ErrNoStack` hint).
  - Creates the token and the CSRF secret, listens, and prints `http://127.0.0.1:<port>/lab/real/?token=<t>`.
  - Opens that URL with `exec.Command(browserArgv(...)...)` unless `--no-open`.
  - Serves until `signal.NotifyContext(SIGINT, SIGTERM)`, then prints "stack is still running; `failcraft down` stops it".
  - `RunFunc` builds a fresh `Deps` for each run, then calls `Execute` and `Save`.

- [ ] **Step 1: Write failing tests** (`httptest` with a fake `RunFunc` and an `fstest.MapFS` static tree):

```go
func TestListenIsLoopbackOnly(t *testing.T)                  // listener address IP is 127.0.0.1
func TestTokenExchangeSetsStrictCookieAndRedirects(t *testing.T) // 303 to "/lab/real/"; Set-Cookie has HttpOnly, SameSite=Strict, Path=/, name failcraft_session_<port>
func TestWrongTokenAndNoCookieAre401(t *testing.T)
func TestHostAllowlist(t *testing.T)                         // 127.0.0.1:P, localhost:P → 200; evil.example:P, 127.0.0.1:<other>, "" → 403
func TestCrossOriginPostRejected(t *testing.T)               // valid cookie + CSRF but Origin http://evil.example → 403; Sec-Fetch-Site: cross-site → 403
func TestCSRFHeaderRequired(t *testing.T)                    // POST /api/runs without, or with a wrong, X-Failcraft-CSRF → 403; the right one → 202
func TestNoCORSHeadersEver(t *testing.T)                     // OPTIONS and GET with Origin: no Access-Control-Allow-Origin on any response
func TestSecurityHeaders(t *testing.T)
func TestStaticServesWasmMimeAndNextAssets(t *testing.T)     // MapFS {lab/real/index.html, _next/static/a.js, engine/0.1.0/failcraft_engine_wasm_bg.wasm} → 200; wasm Content-Type application/wasm
func TestEmbeddedWebIncludesNextDir(t *testing.T)            // assets.Web() → fs.Stat("_next") ok; t.Skip("run make cli-web") when not built
func TestSSEStreamsHistoryThenLive(t *testing.T)             // fake run publishes 3 batches 50 ms apart; an early and a late subscriber both get the 3 batches in order; streams end after done
func TestOneRunAtATime(t *testing.T)                         // second POST while running → 409
func TestRunBodyLimits(t *testing.T)                         // > 1 MiB → 413; unknown field → 400; design ≠ stack design → 409
func TestRunFileDownload(t *testing.T)                       // attachment header + gzip; id "../x" → 404
func TestDevUIMustBeLoopback(t *testing.T)                   // New with http://example.com → error; http://127.0.0.1:<upstream> proxies "/" but not "/api/session"
// cmd/failcraft/ui_test.go
func TestBrowserArgv(t *testing.T)
func TestUINeedsStack(t *testing.T)                          // run(["ui","--no-open"]) with no state → exit 1 and the "failcraft up flashsale" hint
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/server/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint`. Then, as a manual check, at a time when no other lane is editing `apps/web` (`cli-web` builds the whole site): run `PATH=/opt/homebrew/bin:$PATH make cli-web`; run `go test ./internal/server/ -run Embedded` (expected: PASS, not skipped); then, from a second browser profile, open `http://localhost:<port>/api/session` without the token. Expected: 401.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: Real-mode client and `/lab/real/` page (web)

**Wave E — after P4 is complete in `apps/web`, and never while a P3a task edits `apps/web` or `packages/engine-client`.** It needs only Task 14's documented API shapes, so it may run before Task 14 and beside wave D.

**Files:**
- Create: `packages/engine-client/src/real-client.ts`, `packages/engine-client/test/real-client.test.ts`, `apps/web/app/lab/real/page.tsx`, `apps/web/e2e/real.spec.ts`
- Modify: `packages/engine-client/package.json` (`"exports"` gains `"./real": "./src/real-client.ts"`)

**Interfaces:**
- Consumes: the Task 14 API; `EngineClient`, `RunHandle` and `PROTOCOL_VERSION` (P1, as hardened by P3a Task 0); `FlashSaleSummary`, `Check` (with PD3's `estimate?: boolean`), `RunRequest`, `RunUpdate`, `EngineInfo` from `@failcraft/schema-ts` (P2a Task 2); P4's `app/lab/layout.tsx` (noindex) wraps the page.
- Produces:

```ts
export interface StackView { sim: string; design_id: string; project: string;
  services: { name: string; box: string; kind: string; state: string; health: string }[]; default_request: RunRequest }
export interface Session { csrf: string; cli_version: string; engine: EngineInfo; stack: StackView | null }
export interface EventSourceLike { addEventListener(t: "updates", f: (e: { data: string }) => void): void;
  addEventListener(t: "error", f: (e: unknown) => void): void; close(): void }
export interface RealClientDeps { fetch?: typeof fetch; EventSource?: new (url: string) => EventSourceLike }
export interface RealClient extends EngineClient { session(): Promise<Session> }
export const NO_SESSION = "Open the link printed by `failcraft up` or `failcraft ui`: it carries a one-time token.";
export const NOT_CLI = "Real mode runs from the failcraft CLI: `failcraft up flashsale`.";
export function createRealClient(deps?: RealClientDeps): RealClient;
```

- **Client behaviour:**
  - `session()`: `GET /api/session` with `credentials: "same-origin"`, cached. A 401 rejects with `NO_SESSION`; a 404 rejects with `NOT_CLI`.
  - `info()`: `session().engine`, checked against the protocol version exactly as the worker client checks it.
  - `run(req, onUpdates)`:
    1. `POST /api/runs` with `{request: req}` and the header `X-Failcraft-CSRF`.
    2. Open an `EventSource` on `/api/runs/<id>/events`.
    3. Pass every `updates` event to `onUpdates(JSON.parse(data))`.
    4. A `done` update resolves the run; an `error` update rejects it. Either one closes the stream.
    5. An `error` event before done rejects with "lost connection to failcraft" and closes the stream.
  - The handle's `cancel()`: posts the cancel (with the CSRF header), closes the stream, and rejects `done` with `Error("run cancelled")`, the worker client's message.
  - `dispose()` closes every open stream. `crashed` is always `false`.
- **The page** is a client component styled with `Card`, `Stat` and `Badge`:
  - On `session()` failure, `data-testid="status"` shows the message.
  - Otherwise it shows the design ID and the services as text with their state and health, and a **Run** button. The button is disabled while a run is in progress or when there is no stack.
  - **Live stats:** `data-testid` `sent`, `ok`, `sold-out`, `errors` and `p99`. They are summed from the buyers-box counters `requests_total{box="<buyers id>",…}` and taken from the last `latency_ns` p99. The buyers ID is the `kind == "buyers"` box of `default_request.params.design`.
  - A `Badge` reads "measured (real)".
  - **On done**, a checks table from the summary's `sim_summary` (a `FlashSaleSummary`):
    - one row per check, `data-testid="check-<id>"`, showing the status as text (PASS/FAIL/WARN, so not colour alone), the value, and "estimate" when `estimate`;
    - `data-testid="witness"` shows the first oversold witness as `req #<a> and #<b> both read stock = <v>` when its first two events are reads.

- [ ] **Step 1: Write failing tests:**

```ts
// packages/engine-client/test/real-client.test.ts — fake fetch + fake EventSource
test("session 401 rejects with NO_SESSION; 404 with NOT_CLI")
test("run posts {request} with the CSRF header and opens /api/runs/<id>/events")
test("updates are forwarded; done resolves and closes")
test("an error update rejects and closes")
test("a connection error before done rejects with 'lost connection to failcraft'")
test("cancel posts cancel with CSRF and closes")
test("protocol mismatch rejects")
```

```ts
// apps/web/e2e/real.spec.ts — page.route mocks: /api/session (stack with the 01-naive-rmw design), POST /api/runs → 202 {id:"r1"},
// /api/runs/r1/events → text/event-stream body with one metrics batch and one done batch (oversold fail + a lost-update witness; undersold pass with estimate: true)
test("real page runs and shows checks with the witness")  // click Run → check-oversold contains "FAIL"; check-undersold contains "estimate"; witness text matches /req #\d+ and #\d+ both read stock = \d+/
test("without a session the page explains how to open it") // /api/session → 401 → status contains "failcraft up"
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test`. Expected: FAIL.
- [ ] **Step 3:** Implement. Format with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write packages/engine-client apps/web/app/lab/real apps/web/e2e/real.spec.ts`.
- [ ] **Step 4:** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test && PATH=/opt/homebrew/bin:$PATH pnpm typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check packages/engine-client apps/web/app/lab/real apps/web/e2e/real.spec.ts && PATH=/opt/homebrew/bin:$PATH make e2e`. Expected: PASS on Chromium, Firefox and WebKit. Watch item: P4's crawl and sitemap tests must still pass with the new unlinked `/lab/real/` page.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 16: Observability profile (otel-lgtm) and service tracing

**Wave D — after Task 14** (both edit `up.go`; Task 17 edits `render.go` after it).

**Files:**
- Create: `services/internal/svc/otel.go`, `services/internal/svc/otel_test.go`
- Modify: `services/cmd/checkout/main.go`, `services/cmd/fakepay/main.go`, `services/internal/checkout/server.go`, `cli/internal/flashsale/render.go` (+ test), `cli/cmd/failcraft/up.go` (`--observability` is stored in the state; the Grafana URL is printed)

**Interfaces:**
- Produces:
  - `func SetupOTel(ctx context.Context, service string) (shutdown func(context.Context) error, err error)`:
    - If `OTEL_EXPORTER_OTLP_ENDPOINT` is unset, it returns a no-op shutdown and a nil error.
    - Otherwise it sets up `otlptracehttp.New(ctx)` (configured from the environment), `sdktrace.NewTracerProvider(WithBatcher, WithResource(service.name))`, `otel.SetTracerProvider`, and the `propagation.TraceContext` propagator.
  - Checkout wraps its handler with `otelhttp.NewHandler`, sets the pool's `ConnConfig.Tracer = otelpgx.NewTracer()`, and uses `otelhttp.NewTransport` for its payment client. fakepay wraps its handler with `otelhttp.NewHandler`.
  - With `Observability`, the renderer adds the infra service `fc-lgtm`:
    - image `otel-lgtm`, ports 3000 and 4318, 1024 MiB (research figure: about 800 MiB idle);
    - every checkout and fakepay service gets `OTEL_EXPORTER_OTLP_ENDPOINT=http://fc-lgtm:4318`, `OTEL_SERVICE_NAME=<service name>`, and a `service_started` dependency on `fc-lgtm`.
    - The image's built-in OpenTelemetry Collector is the collector, so no separate collector container is started.
  - `up` prints `grafana  http://127.0.0.1:<published 3000>`.

- [ ] **Step 1: Write failing tests:**

```go
func TestOTelNoopWithoutEndpoint(t *testing.T)
func TestOTelExportsSpans(t *testing.T) // httptest receiver records POST /v1/traces; t.Setenv endpoint; SetupOTel; serve one request through otelhttp; shutdown → receiver got ≥ 1 request
// cli/internal/flashsale/render_test.go (added)
func TestObservabilityProfile(t *testing.T) // true → fc-lgtm present and env on checkout + fakepay; false → absent and no OTEL_* env
```

- [ ] **Step 2:** Run `make go-test`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint services-image`. Then, as a manual check: `failcraft up flashsale --design 1 --observability --yes --no-ui` → `failcraft run` → open the printed Grafana URL → Explore → Tempo shows `checkout` traces with pgx spans → `failcraft down --purge --yes`. Expected: PASS, and the traces are visible.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 17: Definition-of-done suite, RAM measurement, docs and CI

**Wave F — after Tasks 15 and 16.** Nothing else runs beside it.

**Files:**
- Create: `cli/e2e/dod_test.go`, `cli/e2e/helpers_test.go` (both `//go:build e2e`)
- Modify: `cli/internal/flashsale/render.go` (measured `MemEstimateMiB`) and `render_test.go`, `cli/internal/preflight/preflight.go` (measured `HeadroomMiB`); shared root files, re-read first: `Makefile`, `.gitignore`, `.github/workflows/ci.yml`, `CONTRIBUTING.md` (P2a and P4 edited it too), `README.md`

**Interfaces:**
- Consumes: the built binary (`go build -o <tmp>/failcraft ./cmd/failcraft` in `TestMain`, which fails with "run make services-image" when the dev image is missing), and `testdata/conformance/flashsale.json` in P2a's format (A8).
- Helpers:
  - `up(t, designJSON []byte)` writes the file and runs `up flashsale --design <file> --yes --no-ui`, with `FAILCRAFT_HOME = t.TempDir()` and `FAILCRAFT_PROJECT = failcraft-e2e`.
  - `runReal(t, scenarioJSON []byte, seed string) (engine.RunFile, []engine.LedgerEntry)` runs `run --scenario <file> --seed <s> --json` and reads the newest `runs/*/ledger.jsonl.gz`.
  - `down(t)` runs `down --purge --yes`, registered with `t.Cleanup`.
  - `check(rf, id)`, `sumCounter(rf, id)`, and `goodput(ledger) = count(ok) / (max ok done_ns − min sent_ns) · 1e9`.
  - Design and scenario mutations set fields at JSON pointers (A1; preset box indices: `buyers` 0, `lb` 1, `checkout` 2, `pg` 3, `pay` 4).
  - `loadConformance()` reads P2a's format (A8): case `preset`/`scenario` paths are relative to `testdata/`; the case's `scenario`, `seed` and `duration_ms` override the top-level ones; `patch` maps JSON pointers to values on the design.
- Makefile:
  - `e2e-real` (added to `.PHONY`): `cli services-image`, then `cd cli && go test -tags e2e -count=1 -timeout 45m ./e2e/...`. It builds `cli` → `cli-assets` → `cli-web`, so run it with `PATH=/opt/homebrew/bin:$PATH`.
  - `ci` gains `go-lint` and `go-test` (ruling P6a-19), in the same change as the CI job's Go setup below.
  - With `FAILCRAFT_MEASURE=1`, the helpers sample `docker stats --no-stream --format '{{json .}}'` every second and write the peak MiB per `dev.failcraft.kind` to `cli/e2e/measured-ram.json` (gitignored; Biome ignores `cli/`).

- [ ] **Step 1: Write the suite** (spec §8.9; the tests are the deliverable):

```go
func TestPreset1Oversells(t *testing.T)            // preset 01, default scenario, seed 2a → oversold status fail, value > 0, and a witness of 4 events whose first two are reads of equal value
func TestPreset1RepeatableReadErrorsInstead(t *testing.T) // preset 01 with /boxes/3/isolation = repeatable_read → oversold pass; sumCounter(`errors_total{box="checkout",code="40001"}`) > 0
func TestPreset2ThroughputCollapses(t *testing.T)  // sweep scenario: skus[0].stock 3000, per_user_limit null, buyers.count 3000, uniform arrival 3000 ms, double_click_prob 0;
    // design: payment latency constant 1 ms, fail_prob 0; checkout app_time constant 2 ms, per_user_limit_check "none"
    // (P2a-5 rejects unique_constraint without per_user_limit 1); postgres max_connections ≥ 100.
    // C1 = replicas 1 × threads 4 × pool 4; C2 = replicas 2 × threads 32 × pool 32.
    // assert goodput(#2,C2) ≤ 1.25·goodput(#2,C1); goodput(#4,C2) ≥ 1.5·goodput(#2,C2); oversold pass in all three runs
func TestPreset2SlowerThanPreset4(t *testing.T)    // default scenario: ledger_summary.latency.p99_ns of #2 > #4
func TestPreset3RetryStorm(t *testing.T)           // default scenario: sumCounter(`retries_total{box="checkout"}`) ≥ Σ orders_confirmed_total; oversold pass
func TestPreset4NeverOversells(t *testing.T)       // seeds 1, 2, 3 → oversold pass every time
func TestConformanceVectorsHoldOnRealInfra(t *testing.T) // every case of testdata/conformance/flashsale.json (A8) on the real run of its preset + patch, scenario and seed:
    // each expect.checks status holds, except on checks the real run marks estimate (undersold), which are logged and skipped (ruling P6a-15);
    // each counters_gt0 id sums to > 0 over the run file's buckets; lost_update_witnesses → oversold has ≥ 1 witness
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH make e2e-real` with OrbStack or Docker running on the 16 GB laptop. Expected: PASS. If an effect does not reproduce, debug it with superpowers:systematic-debugging. Do not loosen a threshold without recording the measured values in the report.
- [ ] **Step 3: Measure RAM.**
  1. Run `FAILCRAFT_MEASURE=1 PATH=/opt/homebrew/bin:$PATH make e2e-real`.
  2. Set each `MemEstimateMiB` to `roundUp16(peak × 1.5)` and `HeadroomMiB` to `roundUp64(peak CLI RSS × 1.5 + 512)`, with the comment `// measured <date> on <machine>: peak N MiB`.
  3. Add this test to `render_test.go`, then run `make go-test`. Expected: PASS.

  ```go
  func TestPresetsFitLeanProfile(t *testing.T) // presets 01–04, with and without observability: Σ MemEstimateMiB + HeadroomMiB ≤ 7168 (spec Lean ≈ 5–7 GB on 16 GB)
  ```
- [ ] **Step 4: Docs and CI.**
  - **`CONTRIBUTING.md`:**
    - Prerequisites: Go 1.26, Docker with Compose ≥ 2.23.1, golangci-lint v2.
    - Commands: `cli-assets`, `services-image`, `cli`, `go-test`, `go-lint`, `go-integration`, `e2e-real`.
    - The repo map gains `cli/`, `services/` and `engine/wasi/`.
    - The UI dev loop: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web dev` plus `failcraft ui --dev-ui http://127.0.0.1:3000`.
    - The conformance-vector rule: fakepay and checkout behaviour changes update `testdata/conformance/*.json` first.
    - Free Docker runtimes for corporate users: Colima, Rancher Desktop, Linux Docker (spec §17).
  - **`README.md`:** replace "a Go CLI will follow" with the quick start `make cli services-image && ./bin/failcraft up flashsale --design 1`.
  - **`ci.yml`:**
    - The existing `ci` job runs `make ci`, which now includes `go-lint` and `go-test` (and so builds the WASI engine), so give that job what they need: add `wasm32-wasip1` to the `dtolnay/rust-toolchain` targets, and before `make ci` add `actions/setup-go@v5` with `go-version-file: cli/go.mod` plus a step `go install github.com/golangci/golangci-lint/v2/cmd/golangci-lint@<the version pinned in make setup>`. No separate Go job is needed.
    - Add the job `real-mode`, which runs only on `schedule` (`cron: "0 3 * * *"`) and `workflow_dispatch`, with a 60 min limit. It runs the same Rust, wasm-bindgen, pnpm and Node setup as the `ci` job (targets `wasm32-unknown-unknown` and `wasm32-wasip1`), then `make cli-assets services-image go-integration e2e-real`. This is the nightly job of spec §9: it fails when a preset's key effect stops reproducing. Accuracy tracking arrives with P7.
    - Guard the existing `ci` job with `if: github.event_name != 'schedule'`.
- [ ] **Step 5: Manual end-to-end check.**
  1. Run `./bin/failcraft up flashsale --design 1`, confirm, and let the browser open `/lab/real/?token=…`.
  2. Click **Run**. Expected: the stats move live; oversold shows FAIL with a "req #… and #… both read stock = …" witness; undersold shows "estimate".
  3. Run `d=$(mktemp -d) && ./bin/failcraft export latest -o "$d/p6a.json.gz" && gunzip -t "$d/p6a.json.gz"`, then `./bin/failcraft down --purge --yes` and `./bin/failcraft prune --yes`.
  4. Run `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.
