# Failcraft P7: Calibration — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the loop between the model and real infrastructure:

- `failcraft calibrate` measures the Postgres and fakepay of the stack that is up (Docker, or the user's own Postgres) and writes a **profile file**.
- Every real run carries a **prediction** from the same seed, made with a profile, plus an accuracy score per metric.
- The web UI shows predicted vs measured, and the workspace's Calibration tab imports and applies profiles.
- A nightly job on the CI runner's local Docker tracks accuracy over time. It fails only when a preset's key effect stops reproducing.

**Architecture:**

- **Formats (Rust, `schema/`).**
  - `Profile` is the §8.5 "Calibration profile". Its measurements use the JSON shape of P6b's `calibrate.Measurement`.
  - `RunFile` gains `profile` (a reference) and `predictions`.
  - `RunUpdate` gains a `prediction` variant, which the CLI streams just before `done`.
  - No engine or model code changes, so every golden stays byte-identical.
- **Applying a profile edits the design.** It replaces the Postgres box's `stmt_time` and `commit_time` and caps `cpu_cores`. It is a pure JSON transform, written once in Go (CLI) and once in TypeScript (browser). Shared vector files pin both. The edit lives in the design, so share links and run files stay reproducible with no hidden profile state.
- **CLI (Go).**
  - `calibrate` reuses P6b's calibration hooks: `ConditionalUpdate`, `LockHold`, `FakepayOverhead` and `run.CaptureEnvironment`. It adds two hooks of the same kind, `Statement` and `Commit`, fits log-normal distributions and saves the profile.
  - `run` applies the chosen profile, runs the exact engine (and the flow engine, P5) through wazero with the same request, and scores the named metrics of D5.
- **Web.** The Calibration tab replaces P3b's empty state. A `PredictionTable` renders on `/lab/real/` and for imported real runs in the Runs tab.
- **Nightly.** `make nightly-real` brings up preset 4, calibrates it with `--quick`, tears it down, then runs P6a's definition-of-done suite with that profile. Each run's predictions are appended to `accuracy.jsonl`, and `cmd/accuracy-report` writes the trend. The GitHub `real-mode` job keeps history in the Actions cache and uploads artifacts. It uses no cloud services and no Kubernetes.

**Tech Stack:**

- Rust 1.99.1 with serde and schemars, already locked.
- Go 1.26 with the standard library, Cobra and pgx v5 (`pgxpool`), all already in `cli/go.mod`. **No new Go modules.**
- Next.js 16 / React 19 / Vitest / Playwright through the existing harness, with Node 26. **No new npm packages.**
- GitHub Actions: `actions/cache/restore@v4`, `actions/cache/save@v4` and `actions/upload-artifact@v4`.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §8.9. Also §6.1 ("Profile"), §6.3 steps 5–6, §8.3 item 3 (parameter source "calibrated"), §8.5 (Run file, Calibration profile), §8.6 (IndexedDB profiles, Compare), §9 ("Real-vs-model regression") and §10.

**Related plans:**

- [Roadmap](2026-11-29-failcraft-roadmap.md), row P7.
- [P6a](2026-11-29-failcraft-p6a-real-mode-core.md): landed Tasks 1–14, which are the CLI, services, run files and local API. Tasks 15–17 are pending.
- [P6b](2026-11-30-failcraft-p6b-real-mode-own-instance.md): Task 9 "Calibration hooks for P7", plus own instance and `Environment.own_postgres`.
- [P5](2026-11-30-failcraft-p5-flow-engine.md): engine `"flow"`.
- [P3b](2026-11-30-failcraft-p3b-workspace-extras.md): Dexie v2, file import/export, the Calibration empty state.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. Every task ends: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** every JS command, including any `make` target that runs pnpm (`schema`, `schema-check`, `cli`, `cli-assets`, `e2e`, `ci`, `nightly-real`), runs as `PATH=/opt/homebrew/bin:$PATH …` (Node 26). If an RTK hook garbles output, re-run it as `rtk bypass <cmd>`.
- **Cloud and Kubernetes are off-limits.** Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d` or `minikube`. Never read or write `~/.kube`, `KUBECONFIG` or `~/.config/gcloud`, because the owner is logged into company accounts. P7 uses local Docker only. A pod-startup benchmark belongs to P8. Any future Kubernetes calibration must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/`, never `~/.kube`.
- **Nightly job:** it runs against the CI runner's local Docker only. It uses no cloud APIs, no registry pushes and no secrets, and `permissions: contents: read` stays as is.
- **Spec rules, verbatim (§8.9):**
  - "Predicted-vs-measured accuracy is **always shown** in the UI and **tracked** in the nightly job."
  - "Accuracy is **not a pass/fail gate**. There are no numeric accuracy targets."
  - The nightly job "**does** fail if a preset's key effect stops reproducing" (§9).
  - "Method: calibrate on isolated components, validate on the whole system."
  - "Default profiles ship with the site. They are labelled 'from published benchmarks/docs' with sources."
  - "Output: a **profile file**, which can be imported into the live site or the local UI."
  - Calibration profile = "Per-component measured parameters with method, date and machine description" (§8.5).
- **Labels of origin (§4):** "Every number must show where it came from: _exact (modelled)_, _estimated (flow)_ or _measured (real)_."
- **Colour rules (§8.6):** red, green and amber are reserved for fail, pass and warn. Accuracy is neither, so accuracy cells use neutral tokens only.
- **Determinism (§5):**
  - No P7 task edits `engine/`, `sims/flashsale/model/` or a golden. Every Rust verification runs `cargo test --locked -p failcraft-registry --test golden` *without* `make goldens`. A golden may change only with a documented reason in the task report and a controller ruling; otherwise stop and report.
  - A prediction is a pure function of (request, profile, engine version), and its `result_hash` is recorded.
  - Profile application is pure.
  - `created` timestamps never enter a hash.
- **P1 contracts:** Rust types in `schema/` are the wire source of truth (`make schema`, `make schema-check`). `u64` JSON values stay at or below 2^53 − 1. Times are integer nanoseconds. Metric IDs look like `name{k="v",...}`. `protocol.ts` is append-only, and the new `RunUpdate` variant is an append that the worker never emits.
- **Security (installed `code-security` skill: path-traversal, sql-injection, secrets):**
  - Profile ids are validated by `^[a-z0-9][a-z0-9-]{0,63}$` before they touch a path.
  - Profile files are opened through `os.Root`, are at most 1 MiB, and are decoded strictly.
  - Directories are 0700 and files 0600.
  - SQL is parameterized or constant.
  - Calibration writes only P6b's reserved SKU `__calibrate__` (P6b D11).
  - Imported files are validated before use (§10).
- **Go:** written test-first, run with `go test -race`. golangci-lint stays clean. During parallel work, verify with module-scoped commands (`cd cli && …`). `make go-test go-lint` runs only in Task 9.
- **Formatting:** `cargo fmt -p failcraft-schema`; `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your TS/JSON paths>`, including every hand-written file under `testdata/`; Go uses the golangci-lint formatters.
- **Shared root files** (`Makefile`, `.gitignore`, `.github/workflows/ci.yml`, `CONTRIBUTING.md`): re-read them right before editing, make minimal targeted edits, never rewrite.

## Review Focus

These are the inputs most likely to hurt a real user that no feature test would naturally exercise. Each has a pinned test in the owning task.

1. **Accuracy read as pass/fail.** A low score must never turn red, block a run or fail CI. Only a lost key effect fails the nightly job. Tests:
   - Task 8 `accuracy cells never use pass/fail colours`;
   - Task 9 `TestReportNeverGatesOnAccuracy`;
   - Task 6 `TestPrintPredictionsHasNoVerdict`.
2. **Hostile or wrong profile files:** an id like `../etc`, a 2 MiB file, unknown fields, another sim's profile, a duplicate component, a zero CPU cap. Each is rejected with one clear line, and nothing is applied or written. Tests:
   - Task 2 `TestInvalidProfileVectors`, `TestProfileFileTooLarge`, `TestResolveRejectsUnknownNames`;
   - Task 3 `invalid profile vectors`;
   - Task 7 `import shows the profile error and stores nothing`.
3. **`calibrate` interrupted (Ctrl-C), failing half-way, or started during a run.** Expected:
   - no `__calibrate__` row left behind;
   - the advisory lock released;
   - fakepay's config restored (P6b's tests);
   - no partial profile file;
   - one clear line when a run holds the lock.

   Tests in Task 5: `TestCalibrateCancelLeavesNothing`, `TestCalibrateRefusesDuringRun`. Task 4: `TestStatementRefusesDuringRun`.
4. **The prediction fails, but the real run succeeded:** an exact engine error, or flow not registered. The run file is still saved and `done` still arrives; predictions are partial or empty, with a warning. Tests in Task 6: `TestPredictSkipsFailingFlow`, `TestPredictExactFailureKeepsRun`, `TestRealRunCarriesPredictions`.
5. **Old or prediction-less run files** (every P6a run file, every exact run exported by P3b). They must still parse in Rust, Go and TypeScript and show "This run file has no prediction." Tests:
   - Task 1 `run_file_without_calibration_fields_round_trips`;
   - Task 2 `TestRunFileDecodesCalibrationFields`;
   - Task 8 `empty predictions show the empty state`, `importing a P6a run file keeps working`.

Two more are pinned:

- **Zero, missing and negative metrics.** Oversold stock goes negative, and a model emits only touched counters. Tests in Task 6: `TestAccuracy` and `TestCompareDropsBothZeroRows`.
- **An own-instance profile must not cap CPU cores with Docker's count.** Test in Task 4: `TestBuildProfile`.

---

## Scope

| In | Out (and where it goes) |
|---|---|
| <ul><li>`failcraft calibrate [--quick] [--out] [--name]` on the stack that is up (Docker or own Postgres)</li><li>Postgres statement, commit, conditional-update-vs-concurrency and lock-hold benchmarks</li><li>fakepay overhead</li><li>Machine description</li><li>Profile files in `$FAILCRAFT_HOME/profiles/`</li><li>Shipped "published" profile</li><li>`run --profile`</li><li>Exact + flow predictions with per-metric accuracy in run files, on the CLI, on `/lab/real/` and in the Runs tab</li><li>Calibration tab (import, list, apply, delete)</li><li>`make nightly-real` and the `real-mode` CI job with accuracy history</li></ul> | <ul><li>Valkey op/Lua, Kafka and RabbitMQ benchmarks: the phase that adds each real box (P6c, P9), per the Extension contract (D11)</li><li>Pod startup: P8, on its isolated kind cluster</li><li>Overlay charts of predicted vs measured series: P3b's Compare tab already overlays runs</li><li>Profile endpoints on the local API: the local UI is the same export, so file import works there</li><li>A `failcraft calibrate` that starts its own containers: it measures the stack you run on</li></ul> |

## Execution gates

| Gate | Needs |
|---|---|
| Task 1 | P5 complete (its Task 15). P6b Task 1 landed, because both edit `schema/src/run_file.rs`. A **Rust-lane gap**: no P2b/P2c/P2d/P3b-1/P3b-2 task in `schema/`, `engine/` or `sims/flashsale/model/`, and no other lane running `make schema`, `make ci` or `make e2e` |
| Tasks 2, 4–6 | Task 1. **P6b complete in `cli/`**: its Task 9 hooks, its own-instance `stackDeps`, the removal of `--faults` |
| Task 3 | Task 1, and Task 2's vector files |
| Task 7 | Task 3. P3b Tasks 6, 7 and 11 (Dexie v2, `files.ts`, the Calibration empty state) |
| Task 8 | Tasks 1, 3 and 7. P6a Task 15 (`/lab/real/` and `real-client.ts`) |
| Task 9 | Tasks 5, 6 and 8. P6a Task 17 (`cli/e2e/`, `make e2e-real`, the `real-mode` CI job) |

If P6c has landed Valkey or the default queue when P7 starts, the reconciler adds one task per new real box after Task 5, following D11.

## Assumed contracts

The P5, P6b and P3b plans (all dated 2026-11-30) are planned, not landed. The names below come from those plans. If a landed name differs, adapt only the consuming step and report the mapping.

| # | Assumption (source) | If different | Used by |
|---|---|---|---|
| P5-1 | `RunRequest.engine = "flow"` for sim `flashsale` passes `create_runner` and WASI `run` (P5 Task 3) | `Predict` records `flow prediction skipped: <engine error>` and keeps the exact prediction | 6 |
| P5-2 | Flow output uses the exact model's metric IDs and a `FlashSaleSummary` with `latency` and `checks` (with `estimate`, plus optional `uncertainty`) (P5 Task 8, "Metric IDs") | A missing metric reads 0 and shows a low score; never an error | 6, 8 |
| P6b-1 | `cli/internal/calibrate` (P6b Task 9): `type Measurement struct { Component, Metric string; Concurrency int; Latency engine.HistSummary; OpsPerSec float64 }` with JSON `component`, `metric`, `concurrency`, `latency`, `ops_per_sec`. Hooks: `ConditionalUpdate(ctx, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error)` (metric `conditional_update_ns`), `LockHold(…)` (`lock_hold_ns`), `FakepayOverhead(ctx, c *http.Client, base string, ops int) (Measurement, error)` (component `fakepay`, `overhead_ns`). Each takes advisory lock `run.AdvisoryLockID` (else `realrun.ErrBusy`), uses SKU `__calibrate__`, and cleans up in `defer`. `concurrency < 1 \|\| ops < concurrency` → `calibrate: need 1 ≤ concurrency ≤ ops` | Task 4 adapts | 2, 4, 5 |
| P6b-2 | `run.CaptureEnvironment(ctx, dc docker.Client, svcs []stack.Service, cliVersion, ownPostgres string) (engine.Environment, error)`. `engine.Environment.OwnPostgres string` (`own_postgres,omitempty`). Rust `Environment.own_postgres: Option<String>` (P6b Tasks 1, 7, 9) | Task 5 adapts | 1, 4, 5 |
| P6b-3 | `stack.State.OwnPostgres` (the DSN; "" on Docker). `flashsale.ParseOwnPostgres(ctx, dsn, lookup)` and `(OwnPostgres).ConnConfig(app string) (*pgx.ConnConfig, error)`. `stackDeps` picks the target (P6b Tasks 3, 7) | Task 5 adapts | 5 |
| P6b-4 | `realrun.Execute`'s summary and run-file steps and `Options` keep P6a's shape. `--faults` and the API `faults` field are gone (P6b Task 10) | The Task 6 implementer inserts the prediction step after the run file is built, wherever that is | 6 |
| P6a-T15 | `apps/web/app/lab/real/page.tsx` handles `RunUpdate[]` batches from `createRealClient().run(req, onUpdates)`. `real-client` forwards every update | — (gate) | 8 |
| P6a-T17 | `cli/e2e/helpers_test.go` has `runReal(t, scenarioJSON []byte, seed string) (engine.RunFile, []engine.LedgerEntry)`, run as `run --scenario <f> --seed <s> --json`. `.github/workflows/ci.yml` has job `real-mode` (cron `0 3 * * *` + `workflow_dispatch`) running `make cli-assets services-image go-integration e2e-real` | — (gate) | 9 |
| P3b-1 | Dexie `version(2)` (`designs`, `runs`, `runBuckets`). `RunRecord.mode/environment/ledger_summary`. `files.ts` `readImport`/`toRunFile`. `validateRunFile` built from `run-file.schema.json`. `EmptyTab` for `calibration` with **Run locally** and **Open Runs** (P3b Tasks 6, 7, 11) | Task 7 bumps to the next Dexie version after whatever has landed | 7, 8 |

## Planner decisions

- **D1. A profile is applied by editing the design.** It is not a hidden setting next to the design. Share links (§8.5: "Design + scenario + seed + engine version") then reproduce the calibrated model exactly, and the inspector shows the applied values.
- **D2. What is calibrated.**
  - `postgres.stmt_time` and `postgres.commit_time`: log-normal fits (D4) of the new `Statement` and `Commit` hooks.
  - On Docker, `postgres.cpu_cores` is capped at Docker's CPU count (`cpu_cores_cap`). The real container gets `cpus = cpu_cores`, so a design cannot get more cores than Docker has. An own-instance profile has no cap, because the server's cores are unknown.
  - Checkout `app_time` and payment `latency` are *injected sleeps* in real mode (P6a), so calibrating them would only measure our own sleep. fakepay overhead, conditional-update-vs-concurrency and lock hold are recorded as measurements (shown, not applied).
  - `ponytail:` the model has no network-RTT slot; add one when nightly latency accuracy shows the gap.
- **D3. Accuracy** = `1 − |predicted − measured| / max(|predicted|, |measured|)`, clamped to [0, 1]. Both zero → 1. Rows where both values are 0 are dropped. It is shown as a percentage with one decimal. No thresholds anywhere.
- **D4. Fit.**
  - `p99 ≤ p50` → `{"kind":"constant","ns":p50}`.
  - Otherwise `{"kind":"log_normal","median_ns":p50,"sigma":σ}`, with `σ = ln(p99/p50) / 2.3263478740408408`, clamped to [0.01, 3.0] and rounded to 4 decimals.
  - `count == 0` → error `no samples`.
- **D5. Accuracy metrics.** These are the named rows, aligned with P5's F14 names. `B`, `C` and `P` are the first buyers, checkout and postgres box ids; sums run over all buckets; "Σ SKUs" means over every SKU. The list is pinned by `testdata/calibration/accuracy-metrics.json`, which the Go and TS tests both read.

  | metric | definition |
  |---|---|
  | `orders_confirmed` | Σ `orders_confirmed_total{sku=*}` |
  | `sell_out_s` | `end_ns / 1e9` of the first bucket where Σ SKUs gauge `stock_true` ≤ 0.5; else `duration_ms / 1000` |
  | `ok`, `sold_out`, `limit_exceeded`, `payment_failed` | Σ `requests_total{box=B,outcome=<same>}` |
  | `client_failures` | Σ `requests_total{box=B,outcome=error}` + `…outcome=timeout` |
  | `latency_p50_ms`, `latency_p99_ms` | `sim_summary.latency.p50_ns / 1e6`, `.p99_ns / 1e6` |
  | `retries_checkout` | Σ `retries_total{box=C}` |
  | `errors_40001`, `errors_timeout` | Σ `errors_total{box=C,code="40001"}`, `…code="timeout"` |
  | `peak_queue_depth` | max gauge `queue_depth{box=C}` |
  | `peak_db_connections` | max gauge `db_connections{box=P}` |
  | `check:<id>` | `value` of each check in `sim_summary.checks`, in `CheckId` order |

  A missing counter or gauge reads 0.
- **D6. Profile resolution** (`run --profile`, default `auto`):
  1. `auto`: the newest `calibrated` profile in `$FAILCRAFT_HOME/profiles/` (by `created`); otherwise the embedded `published` profile.
  2. `published`: the embedded profile.
  3. A name matching the id regex whose file exists: that file.
  4. A value ending in `.json`: that path.
  5. Anything else: `no profile "<arg>": use auto, published, a profile id from failcraft calibrate, or a .json path`.

  The CLI prints `prediction profile: <name> (<source>)` on stderr.
- **D7. `calibrate` measures the stack that is up.** That is the same Postgres and fakepay that `run` uses, on Docker or the user's own instance. It needs no extra containers, and an own instance is calibrated for free.
  - It connects from the CLI the way `stackDeps` does.
  - "Isolated components" (§8.9) means each hook measures one component with no traffic running. P6b's advisory lock enforces this.
  - `ponytail:` on Docker the samples include the published-port forwarding latency, which the real path (container → Toxiproxy → Postgres) does not. Nightly accuracy shows that bias; move the hooks inside the network (a checkout admin endpoint) if it matters.
- **D8. Benchmark plan.** Each step gets one discarded warm-up call first, at concurrency 1 with ops = 100, or 20 with `--quick`.

  | step | hook | full: concurrency × ops | `--quick` | feeds |
  |---|---|---|---|---|
  | `stmt` | `Statement` (Task 4) | 1 × 2000 | 1 × 200 | `stmt_time` |
  | `commit` | `Commit` (Task 4) | 1 × 2000 | 1 × 200 | `commit_time` |
  | `conditional_update` | `ConditionalUpdate` (P6b) | {1, 2, 4, 8, 16, 32} × 1000 | {1, 8, 32} × 200 | measurement only |
  | `lock_hold` | `LockHold` (P6b) | 1 × 1000 | 1 × 200 | measurement only |
  | `fakepay_overhead` | `FakepayOverhead` (P6b) | 1000 | 200 | measurement only; skipped when the design has no payment box |

  The pool used is `MaxConns` 34: the 32 workers plus P6b's lock connection plus one spare.
- **D9. Predictions are made by the CLI**, inside `realrun.Execute`, after the real summary and before `done`. They are stored in the run file and streamed as `{"type":"prediction",…}`. The browser never recomputes them, so the CLI, the nightly job and the UI show identical numbers.
- **D10. The published profile** equals the presets' current Postgres values: `stmt_time` exponential with a 300 µs mean, `commit_time` exponential with a 1 ms mean, no cap.
  - Task 2's vectors pin "applying `published` changes nothing in presets 01–04", so presets and profile cannot drift.
  - Its `sources` are copied from `sims/flashsale/content/boxes/postgres.mdx`. Its `method` must say plainly that no cited source states these two numbers ("Failcraft defaults: no cited benchmark states these numbers yet").
  - **Ruling needed (owner):** the spec says default profiles are labelled "from published benchmarks/docs", but the shipped numbers come from the P2a plan. Do not invent sources. A content task may later replace the values together with the presets, and that changes goldens with a documented reason.
- **D11. Extension contract for later real boxes.** Each later phase that adds a real box adds four things:
  1. a `ComponentProfile` variant;
  2. a calibration hook in `cli/internal/calibrate` (P6b's style: advisory lock, a reserved key, cleanup in `defer`);
  3. an apply rule plus a vector case;
  4. published defaults with sources.

  Pod startup is P8's, on its isolated kind cluster with a dedicated `KUBECONFIG` under `tmp/`.
- **D12. Nightly accuracy reuses the key-effect runs.** P6a's definition-of-done helpers pass `--profile $FAILCRAFT_PROFILE` and append each run's predictions to `$FAILCRAFT_ACCURACY_OUT`. No extra test runs are needed, and the gate and the tracking see the same runs.
  - History is kept in the Actions cache: key `accuracy-history-<run_id>`, restore prefix `accuracy-history-`.
  - Every night's directory is also uploaded as an artifact kept for 90 days.
  - `ponytail:` cache eviction resets the trend; the artifacts still hold every night. Move the history to a release asset if a longer trend matters.

## File Structure

```
schema/src/profile.rs                      # new: Profile, ProfileSource, ComponentProfile, PostgresProfile, Source, Measurement
schema/src/run_file.rs  run.rs  lib.rs  bin/export_schemas.rs     # RunFile.profile/predictions, ProfileRef, Prediction, MetricAccuracy; RunUpdate::Prediction
schema/generated/profile.schema.json (new)  run-file.schema.json  run-update.schema.json   # generated
packages/schema-ts/scripts/gen.mjs  src/index.ts  src/generated.ts                      # + "profile"
testdata/flashsale/profiles/published.json                                              # shipped default (D10)
testdata/calibration/{apply-profile.json,invalid-profiles.json,accuracy-metrics.json}   # Go + TS vectors
cli/internal/engine/types.go               # Go mirrors (+ Measurement moved here from P6b's calibrate package)
cli/internal/calibrate/  profile.go apply.go hooks.go fit.go build.go (+ _test.go)       # next to P6b's calibrate.go
cli/internal/run/predict.go (+ predict_test.go)  run.go  metrics.go
cli/cmd/failcraft/calibrate.go (+ calibrate_test.go, calibrate_integration_test.go)  run.go  ui.go  app.go
cli/cmd/accuracy-report/main.go (+ main_test.go)
cli/e2e/helpers_test.go                    # P6a Task 17 file
sims/flashsale/ui/src/profile.ts  prediction.ts  index.ts  (+ test/profile.test.ts, test/prediction.test.ts)
apps/web/lib/workspace/storage.ts  profiles.ts (new)  store.ts  files.ts
apps/web/components/workspace/calibration-tab.tsx (new)  workspace.tsx  runs-tab.tsx
apps/web/components/real/prediction-table.tsx (new)   apps/web/app/lab/real/page.tsx
apps/web/content/docs/run-locally.mdx
Makefile  .gitignore  .github/workflows/ci.yml  CONTRIBUTING.md
```

---

### Task 1: Profile, prediction and run-file formats (Rust → JSON Schema → TS)

**Files:**
- Create: `schema/src/profile.rs`, `testdata/flashsale/profiles/published.json`
- Modify: `schema/src/run_file.rs`, `schema/src/run.rs` (`RunUpdate`), `schema/src/lib.rs`, `schema/src/bin/export_schemas.rs`, `packages/schema-ts/scripts/gen.mjs` (`names` gains `"profile"` right after `"run-file"`), `packages/schema-ts/src/index.ts`
- Generated: `schema/generated/{profile,run-file,run-update}.schema.json`, `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Consumes: `Dist`, `HistSummary`, `EngineKind`, `Environment` (with P6b's `own_postgres`).
- Produces (re-exported at the crate root and from `@failcraft/schema-ts`):

```rust
#[serde(deny_unknown_fields)]
pub struct Profile { pub schema_version: u32, pub sim: String, pub id: String, pub name: String,
    pub source: ProfileSource, pub created: String /* RFC 3339 UTC */,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub machine: Option<Environment>,
    pub components: Vec<ComponentProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub measurements: Vec<Measurement> }
#[serde(rename_all = "snake_case")] pub enum ProfileSource { Published, Calibrated }
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ComponentProfile { Postgres(PostgresProfile) }
#[serde(deny_unknown_fields)]
pub struct PostgresProfile { /* each Option: default + skip_serializing_if none */
    pub stmt_time: Option<Dist>, pub commit_time: Option<Dist>, pub cpu_cores_cap: Option<u32>,
    pub method: String, #[serde(default, skip_serializing_if = "Vec::is_empty")] pub sources: Vec<Source> }
#[serde(deny_unknown_fields)] pub struct Source { pub title: String, pub url: String }
/// P6b's calibrate.Measurement JSON, verbatim.
#[serde(deny_unknown_fields)]
pub struct Measurement { pub component: String, pub metric: String, pub concurrency: u32, pub latency: HistSummary, pub ops_per_sec: f64 }

// run_file.rs — RunFile gains, after ledger_summary:
#[serde(default, skip_serializing_if = "Option::is_none")] pub profile: Option<ProfileRef>,
#[serde(default, skip_serializing_if = "Vec::is_empty")]  pub predictions: Vec<Prediction>,
pub struct ProfileRef { pub id: String, pub name: String, pub source: ProfileSource, pub created: String }
pub struct Prediction { pub engine: EngineKind, pub engine_version: String, pub result_hash: String, pub metrics: Vec<MetricAccuracy> }
pub struct MetricAccuracy { pub metric: String, pub predicted: f64, pub measured: f64, pub accuracy: f64 }

// run.rs — RunUpdate gains (appended last):
Prediction { profile: ProfileRef, predictions: Vec<Prediction> },   // {"type":"prediction",…}
```

- `published.json`, per D10: `{"schema_version":1,"sim":"flashsale","id":"published","name":"Published defaults","source":"published","created":"2026-11-29T00:00:00Z","components":[{"kind":"postgres","stmt_time":{"kind":"exponential","mean_ns":300000},"commit_time":{"kind":"exponential","mean_ns":1000000},"method":"Failcraft defaults: no cited benchmark states these numbers yet.","sources":[…the 7 entries of postgres.mdx frontmatter, title and url verbatim…]}]}`.

- [ ] **Step 1: Write the failing tests** (inline `#[cfg(test)]` in `profile.rs`, `run_file.rs` and `run.rs`)

```rust
#[test] fn published_profile_fixture_parses()   // read ../testdata/flashsale/profiles/published.json → source Published; sim "flashsale";
    // components[0] == Postgres{stmt_time: Some(Exponential{mean_ns: 300_000}), commit_time: Some(Exponential{mean_ns: 1_000_000}), cpu_cores_cap: None, ..}
#[test] fn profile_rejects_unknown_fields()      // top-level "extra":1 → err contains "unknown field `extra`"; component "stmt_tme" → contains "unknown field `stmt_tme`"
#[test] fn measurement_matches_p6b_json()        // {"component":"postgres","metric":"lock_hold_ns","concurrency":1,"latency":{count,p50_ns,p95_ns,p99_ns,max_ns},"ops_per_sec":812.5} round-trips equal
#[test] fn run_file_without_calibration_fields_round_trips() // a P6a-shaped RunFile JSON (no profile/predictions) → parse → to_value has no "profile" and no "predictions" key
#[test] fn run_file_carries_predictions()         // profile Some + one Prediction{engine: Exact, metrics:[{metric:"ok",predicted:90.0,measured:100.0,accuracy:0.9}]} round-trips equal
#[test] fn run_update_prediction_is_tagged()      // to_value(RunUpdate::Prediction{..})["type"] == "prediction"
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `cargo test --locked -p failcraft-schema`
Expected: FAIL (`Profile` not found).

- [ ] **Step 3: Implement** the types above. Export `("profile.schema.json", render::<Profile>())`. Add the `index.ts` type exports `Profile, ProfileSource, ComponentProfile, PostgresProfile, Source, Measurement, ProfileRef, Prediction, MetricAccuracy`. Then run `PATH=/opt/homebrew/bin:$PATH make schema` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/flashsale/profiles packages/schema-ts`.

- [ ] **Step 4: Verify**

Run: `cargo fmt -p failcraft-schema && cargo test --locked -p failcraft-schema && cargo test --locked -p failcraft-registry --test golden && cargo test --locked -p failcraft-engine-wasi && cargo clippy --locked --workspace --all-targets -- -D warnings && PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm typecheck`
Expected: all PASS; the goldens are unchanged; `gen.mjs` reports no `conflicting $defs`.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Go mirrors, profile files and `Apply` (CLI)

**Files:**
- Create: `cli/internal/calibrate/profile.go`, `apply.go`, `profile_test.go`, `apply_test.go`; `testdata/calibration/apply-profile.json`, `testdata/calibration/invalid-profiles.json`
- Modify:
  - `cli/internal/engine/types.go` (+ a test in `engine_test.go`).
  - `cli/internal/calibrate/calibrate.go` (P6b): its `Measurement` struct moves to `engine.Measurement`, and the package keeps `type Measurement = engine.Measurement`. The JSON is unchanged and P6b's tests stay green.
  - `Makefile`: `cli-sims` also copies `testdata/flashsale/profiles` into `cli/internal/assets/dist/flashsale/`.
  - `cli/internal/assets/assets_test.go`, only if it lists embedded files.

**Interfaces:**
- Consumes: Task 1's JSON shapes and `published.json`; P6b-1.
- Produces:

```go
// engine/types.go
type Measurement struct { Component string `json:"component"`; Metric string `json:"metric"`; Concurrency int `json:"concurrency"`; Latency HistSummary `json:"latency"`; OpsPerSec float64 `json:"ops_per_sec"` }
type ProfileRef struct { ID string `json:"id"`; Name string `json:"name"`; Source string `json:"source"`; Created string `json:"created"` }
type MetricAccuracy struct { Metric string `json:"metric"`; Predicted float64 `json:"predicted"`; Measured float64 `json:"measured"`; Accuracy float64 `json:"accuracy"` }
type Prediction struct { Engine string `json:"engine"`; EngineVersion string `json:"engine_version"`; ResultHash string `json:"result_hash"`; Metrics []MetricAccuracy `json:"metrics"` }
// RunFile gains: Profile *ProfileRef `json:"profile,omitempty"`; Predictions []Prediction `json:"predictions,omitempty"`
type Profile struct { SchemaVersion int `json:"schema_version"`; Sim, ID, Name, Source, Created string /* json sim,id,name,source,created */;
    Machine *Environment `json:"machine,omitempty"`; Components []ComponentProfile `json:"components"`; Measurements []Measurement `json:"measurements,omitempty"` }
type ComponentProfile struct { Kind string `json:"kind"`; StmtTime json.RawMessage `json:"stmt_time,omitempty"`; CommitTime json.RawMessage `json:"commit_time,omitempty"`;
    CPUCoresCap *uint32 `json:"cpu_cores_cap,omitempty"`; Method string `json:"method"`; Sources []Source `json:"sources,omitempty"` }
type Source struct { Title string `json:"title"`; URL string `json:"url"` }

// calibrate/profile.go
const MaxProfileBytes = 1 << 20
func Parse(b []byte) (engine.Profile, error)        // strict (DisallowUnknownFields), then Validate
func Validate(p engine.Profile) error
func Save(home string, p engine.Profile) (path string, err error)  // <home>/profiles/<id>.json via os.Root; dir 0700, file 0600; temp + rename
func List(home string) ([]engine.Profile, error)    // newest Created first; a missing dir gives an empty list
func Resolve(home, arg string, published []byte) (engine.Profile, error) // D6
func Ref(p engine.Profile) engine.ProfileRef
// calibrate/apply.go
func Apply(design json.RawMessage, p engine.Profile) (out json.RawMessage, changed int, err error)
```

- **`Validate` messages.** These are exact; the TS side uses the same strings.

  | Condition | Message |
  |---|---|
  | `schema_version != 1` | `profile schema_version %d is not supported (want 1)` |
  | sim not `"flashsale"` | `profile is for sim %q, not "flashsale"` |
  | id fails `^[a-z0-9][a-z0-9-]{0,63}$` | `profile id %q must match ^[a-z0-9][a-z0-9-]{0,63}$` |
  | name empty or over 200 runes | `profile name must be 1–200 characters` |
  | bad source | `profile source %q must be "published" or "calibrated"` |
  | `created` fails `time.RFC3339` | `profile created %q is not an RFC 3339 time` |
  | other component kind | `unknown component kind %q` |
  | repeated kind | `component %q appears twice` |
  | cap 0 | `cpu_cores_cap must be at least 1` |

  The Dist contents are not checked here. The engine (`Validate` on the predicted request) and the browser's `validateParams` reject bad ones, naming the box.
- **`Apply` rule.** For every box with `"kind":"postgres"`:
  - replace `stmt_time` and `commit_time` when the profile has them;
  - set `cpu_cores = min(cpu_cores, cap)` when there is a cap.

  `changed` counts the fields whose JSON value actually differs. Decode with `UseNumber` so integers survive. Other boxes and fields stay untouched.
- **Read limits.** A path read is capped: over `MaxProfileBytes` → `profile file is larger than 1 MiB`.
- **`apply-profile.json`** = `{"version":1,"cases":[{"name","design":"<path under testdata/>","profile":"<path>" | {inline},"changed":n,"expect":{"<JSON pointer>":value}}]}`. Cases:
  1. `published` on each of presets 01–04 → changed 0, `expect {}`.
  2. "calibrated sets times and caps cores" on preset 04, with stmt `{"kind":"log_normal","median_ns":180000,"sigma":0.6}`, commit `{"kind":"log_normal","median_ns":450000,"sigma":0.5}` and cap 2 → changed 3; `/boxes/3/stmt_time`, `/boxes/3/commit_time` and `/boxes/3/cpu_cores` = 2.
  3. "a cap above cpu_cores changes nothing": cap 64 only → changed 0.
  4. "no components": `components: []` → changed 0.
- **`invalid-profiles.json`** = `{"version":1,"base":"flashsale/profiles/published.json","cases":[{"name","set":{"<pointer>":value},"error":"<substring>"}]}`. Cases:

  | set | error |
  |---|---|
  | `/extra: 1` | `unknown field "extra"` |
  | `/sim: "other"` | `profile is for sim "other", not "flashsale"` |
  | `/id: "../etc"` | `profile id "../etc" must match` |
  | `/schema_version: 2` | `schema_version 2 is not supported` |
  | `/source: "guess"` | `must be "published" or "calibrated"` |
  | `/created: "yesterday"` | `is not an RFC 3339 time` |
  | `/components/0/kind: "valkey"` | `unknown component kind "valkey"` |
  | `/components/0/cpu_cores_cap: 0` | `cpu_cores_cap must be at least 1` |
  | `/name: ""` | `profile name must be 1–200 characters` |
  | `/components/1`: a copy of component 0 | `component "postgres" appears twice` |

- [ ] **Step 1: Write the failing tests**

```go
func TestApplyProfileVectors(t *testing.T)     // every case: changed == case.changed; out equals design with expect applied (compare as decoded JSON)
func TestInvalidProfileVectors(t *testing.T)   // every case: Parse(base with set) error contains case.error
func TestResolve(t *testing.T)                 // empty home: "auto" and "" → id "published"; Save two calibrated (created …-01T…, …-02T…) → "auto" gives the 02 one;
                                               // "published" → published; saved id → that profile; "<tmp>/p.json" path → parsed
func TestResolveRejectsUnknownNames(t *testing.T) // "../x" and "nope" → error `no profile "../x": use auto, published, …`; nothing outside <home>/profiles is read
func TestSaveUsesPrivateModes(t *testing.T)    // file mode 0600, dir 0700; Save then List round-trips equal
func TestProfileFileTooLarge(t *testing.T)     // a MaxProfileBytes+1 byte .json path → "profile file is larger than 1 MiB"
// engine_test.go
func TestRunFileDecodesCalibrationFields(t *testing.T) // strict decode of a run file with profile + predictions; a P6a run file without them re-encodes with neither key
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cd cli && go test -race ./internal/calibrate/... ./internal/engine/...`
Expected: FAIL (undefined: `Parse`).

- [ ] **Step 3: Implement** the above. Then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/calibration`.

- [ ] **Step 4: Verify**

Run: `make cli-wasm cli-sims && cd cli && go test -race ./... && golangci-lint run ./...`
Expected: PASS, including P6b's `calibrate_test.go`; lint clean.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: TypeScript profile parsing, apply and labels (`sims/flashsale/ui`)

**Files:**
- Create: `sims/flashsale/ui/src/profile.ts`, `sims/flashsale/ui/test/profile.test.ts`
- Modify: `sims/flashsale/ui/src/index.ts` (`export * from "./profile"`)

**Interfaces:**
- Consumes: `Profile`, `Design`, `Dist` (`@failcraft/schema-ts`); `fmtDuration`; Task 2's vector files.
- Produces:

```ts
export const PUBLISHED_PROFILE: Profile;                  // imported from testdata/flashsale/profiles/published.json (as presets.ts imports presets)
export class ProfileError extends Error { override name = "ProfileError" }
export function parseProfile(v: unknown): Profile;        // throws ProfileError with Task 2's exact messages; unknown keys → `unknown field "<key>"` (top level, component, source, measurement)
export function applyProfile(design: Design, p: Profile): { design: Design; changed: number }; // Task 2's rule; never mutates its input
export function profileSourceLabel(p: Profile): string;
export function fmtDist(d: Dist): string;
```

- **`profileSourceLabel`:**
  - `published` → `From published benchmarks and docs`;
  - `calibrated` with `machine.own_postgres` → `Calibrated on your Postgres ${own_postgres}, ${created.slice(0, 10)}`;
  - `calibrated` otherwise → `Calibrated on ${host_os}/${host_arch}, ${docker_cpus} CPUs, ${created.slice(0, 10)}`;
  - `calibrated` without `machine` → `Calibrated ${created.slice(0, 10)}`.
- **`fmtDist`:**
  - constant → `fmtDuration(ns)`;
  - exponential → `exponential, mean ${fmtDuration(mean_ns)}`;
  - uniform → `uniform ${fmtDuration(min)}–${fmtDuration(max)}`;
  - log_normal → `log-normal, median ${fmtDuration(median_ns)}, σ ${sigma}`.
- **RFC 3339 check:** `/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/` and `!Number.isNaN(Date.parse(s))`.

- [ ] **Step 1: Write the failing tests**

```ts
test("apply-profile vectors")          // for each case of testdata/calibration/apply-profile.json: changed and resulting pointers match; input deep-equals a structuredClone taken before
test("invalid profile vectors")        // each case of invalid-profiles.json: parseProfile throws ProfileError whose message contains case.error
test("published profile parses and labels") // parseProfile(PUBLISHED_PROFILE) ok; profileSourceLabel → "From published benchmarks and docs"
test("calibrated labels name the machine")  // docker machine {host_os:"darwin",host_arch:"arm64",docker_cpus:8,…}, created "2026-12-01T03:00:00Z" → "Calibrated on darwin/arm64, 8 CPUs, 2026-12-01";
                                            // with own_postgres "17.2" → "Calibrated on your Postgres 17.2, 2026-12-01"
test("fmtDist")                        // {kind:"log_normal",median_ns:180000,sigma:0.6} → contains "log-normal" and "σ 0.6"; exponential 300000 → starts "exponential, mean"
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: FAIL (`./profile` not found).

- [ ] **Step 3: Implement.** Format with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write sims/flashsale/ui`.

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm typecheck`
Expected: PASS.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: `Statement` and `Commit` hooks, the fit and the profile builder

**Files:**
- Create: `cli/internal/calibrate/hooks.go`, `fit.go`, `build.go`, `fit_test.go`, `build_test.go`, `hooks_integration_test.go` (`//go:build integration`)
- Modify: `cli/internal/calibrate/calibrate.go` (P6b), only to share its lock + `__calibrate__` setup. If each P6b hook inlines that setup, first extract it unchanged into `func withCalibrationSKU(ctx context.Context, pool *pgxpool.Pool, fn func(ctx context.Context) error) error`; P6b's tests stay green.

**Interfaces:**
- Consumes: P6b-1 (hook conventions, `run.AdvisoryLockID`, `realrun.ErrBusy`, `Summary(*hdrhistogram.Histogram)`), `engine.Measurement`/`Profile` (Task 2), `Validate`.
- Produces:

```go
func Statement(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error) // Component "postgres", Metric "stmt_ns"
    // each op on a pooled conn: BEGIN; time `SELECT stock FROM skus WHERE id = '__calibrate__'`; COMMIT
func Commit(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error)    // Metric "commit_ns"
    // each op: BEGIN; UPDATE skus SET stock = stock WHERE id = '__calibrate__'; time COMMIT
func FitLogNormal(h engine.HistSummary) (json.RawMessage, error)                                   // D4
type Step struct { Name string; Concurrency, Ops int } // Name ∈ stmt | commit | conditional_update | lock_hold | fakepay_overhead
func Plan(quick, withFakepay bool) (warmups, runs []Step)                                          // D8, in table order; one warm-up per step name
func Build(ms []Measurement, env engine.Environment, now time.Time, name string) (engine.Profile, error)
```

- **Shared hook conventions** (as in P6b): the same concurrency/ops check and message, the advisory lock (`realrun.ErrBusy` when held), the `__calibrate__` row, cleanup in `defer`, HDR → `Summary`, and `OpsPerSec = ops / wall seconds`.
- **`Build`:**
  - `id`: `"cal-" + strings.ToLower(now.UTC().Format("20060102T150405Z"))`.
  - `name`: the given name, or else `Calibrated on <host_os>/<host_arch>, <docker_cpus> CPUs, <YYYY-MM-DD>` on Docker, or `Calibrated on Postgres <own_postgres>, <host_os>/<host_arch>, <YYYY-MM-DD>` when `env.OwnPostgres != ""`.
  - `created`: RFC 3339 UTC; `source`: `calibrated`; `machine`: `&env`.
  - One postgres component:
    - `stmt_time` = `FitLogNormal` of the `stmt_ns` measurement at concurrency 1;
    - `commit_time` likewise from `commit_ns`;
    - `cpu_cores_cap` = `env.DockerCPUs`, only when `env.OwnPostgres == ""` and `DockerCPUs > 0`;
    - `method` = `CLI calibration hooks against the stack's Postgres; log-normal fit from p50 and p99 (stmt c=1 n=<count>, commit c=1 n=<count>)`.
  - `measurements` = `ms` in the order given.
  - Missing `stmt_ns` or `commit_ns` → error `profile needs the stmt_ns and commit_ns measurements`. The result passes `Validate`.

- [ ] **Step 1: Write the failing tests**

```go
func TestFitLogNormal(t *testing.T)   // {Count:1,P50Ns:1e6,P99Ns:1e7} → {"kind":"log_normal","median_ns":1000000,"sigma":0.9898}; P50=P99=100 → {"kind":"constant","ns":100};
                                      // P50 100, P99 1e12 → sigma 3; Count 0 → error "no samples"
func TestPlan(t *testing.T)           // quick: conditional_update concurrencies [1 8 32], every ops 200, warm-ups ops 20 at concurrency 1; full: [1 2 4 8 16 32] × 1000, stmt 2000;
                                      // withFakepay false → no fakepay_overhead step
func TestBuildProfile(t *testing.T)   // stmt + commit + lock_hold measurements, env{DockerCPUs: 8}, now 2026-12-01T03:00:00Z → id "cal-20261201t030000z"; Validate ok; cap 8; measurements in input order;
                                      // env{OwnPostgres: "17.2", DockerCPUs: 8} → no cap and name contains "Postgres 17.2"; without commit_ns → the error above
// hooks_integration_test.go — the Postgres helper P6b's calibrate_integration_test.go uses
func TestStatementMeasures(t *testing.T)        // concurrency 1, ops 50 → Count 50, Metric "stmt_ns", 0 < P50 ≤ P99 ≤ Max, OpsPerSec > 0; no __calibrate__ row afterwards; other skus rows unchanged
func TestCommitMeasures(t *testing.T)           // same, Metric "commit_ns"
func TestStatementRefusesDuringRun(t *testing.T) // another connection holds pg_advisory_lock(727274) → errors.Is(err, realrun.ErrBusy)
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cd cli && go test -race ./internal/calibrate/... -run 'Fit|Plan|Build'`
Expected: FAIL (undefined: `FitLogNormal`).

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Verify**

Run: `cd cli && go test -race ./internal/calibrate/... && go test -race -tags integration ./internal/calibrate/... && golangci-lint run ./...`
Expected: PASS; the integration test needs Docker.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: `failcraft calibrate`

**Files:**
- Create: `cli/cmd/failcraft/calibrate.go`, `calibrate_test.go`, `calibrate_integration_test.go` (`//go:build integration`)
- Modify: `cli/cmd/failcraft/app.go` (`AddCommand(newCalibrateCmd(a))`); `cli/cmd/failcraft/run.go`, only to extract `(a *app) stackPool` from `stackDeps`'s connection logic, without changing behaviour

**Interfaces:**
- Consumes: Task 4 (`Plan`, `Statement`, `Commit`, `Build`), P6b-1 hooks, P6b-2 `run.CaptureEnvironment`, P6b-3 target selection, Task 2 (`Save`), `stack.LoadState`/`Endpoints`, `flashsale.Services`.
- Produces:

```go
func (a *app) stackPool(ctx context.Context, st stack.State, maxConns int32) (*pgxpool.Pool, error)
    // Docker: published postgres port + flashsale.SuperDSN; own instance: ParseOwnPostgres(st.OwnPostgres) → ConnConfig("failcraft-calibrate") as the pool's ConnConfig
func newCalibrateCmd(a *app) *cobra.Command   // calibrate [sim] --quick --out <file> --name <text>
```

- **Steps of `calibrate`:**
  1. Only `flashsale` is accepted.
  2. `stack.LoadState`. `ErrNoStack` → ``no stack is up: run `failcraft up flashsale` first; calibrate measures that stack's Postgres and fakepay``.
  3. Open `stackPool(…, 34)`. The fakepay base URL is the payment box's published 8080 port, found as `stackDeps` finds it; "" means there is no payment box.
  4. Call `run.CaptureEnvironment` with the same `svcs` and `ownPostgres` arguments that `run` passes.
  5. `signal.NotifyContext(ctx, os.Interrupt)`.
  6. For each `Plan(quick, fakepay != "")` step, call the matching hook: warm-ups first (discarded), then the runs. Print one line per run on stderr: `bench <step> c=<c> n=<ops>  p50 <dur>  p99 <dur>  <ops/s> ops/s`.
  7. `realrun.ErrBusy` → `a run is in progress on this stack: calibrate after it finishes`.
  8. `Build`, then `Save`. With `--out`, write the same indented JSON through a temp file and rename (0600). Nothing is written before every step has succeeded.
  9. Print a table `PARAM  VALUE` (`stmt_time`, `commit_time`, `cpu_cores_cap`), then `profile saved: <id>`, `  file: <path>` and `  use it: failcraft run --profile <id>, or import the file in the workspace's Calibration tab`.
- **Exit codes:** 0 on success, 1 on any error. It starts and stops no containers and needs no confirmation: it touches only P6b's reserved SKU, inside the stack's own database or schema.

- [ ] **Step 1: Write the failing tests**

```go
// calibrate_test.go (no Docker)
func TestCalibrateNeedsAStack(t *testing.T)       // FAILCRAFT_HOME empty → exit 1, stderr has "no stack is up: run `failcraft up flashsale` first"
func TestCalibrateRejectsOtherSims(t *testing.T)  // calibrate toy → exit 1, `unknown sim "toy"`
// calibrate_integration_test.go — reuse run_integration_test.go's stack helpers (preset 04 up under a temp FAILCRAFT_HOME)
func TestCalibrateOnStack(t *testing.T)           // calibrate --quick --out <tmp>/p.json → exit 0; calibrate.Parse(file) ok; source "calibrated"; listed by calibrate.List(home);
                                                  // measurements metrics in order [stmt_ns commit_ns conditional_update_ns×3 lock_hold_ns overhead_ns]; stmt median_ns in [10_000, 50_000_000]
func TestCalibrateCancelLeavesNothing(t *testing.T) // cancel the ExecuteContext ctx during conditional_update → returns non-zero; no file in <home>/profiles and no --out file;
                                                  // SELECT count(*) FROM skus WHERE id='__calibrate__' == 0; pg_try_advisory_lock(727274) from a new connection succeeds
func TestCalibrateRefusesDuringRun(t *testing.T)  // hold pg_advisory_lock(727274) on another connection → exit 1, stderr has "a run is in progress on this stack"
func TestRunAfterCalibrateStartsClean(t *testing.T) // calibrate --quick, then run (preset 04, seed 2a) → oversold pass; the snapshot has no __calibrate__ SKU
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cd cli && go test -race ./cmd/failcraft/... -run 'Calibrat'`
Expected: FAIL (unknown command "calibrate").

- [ ] **Step 3: Implement.** `run`'s and `ui`'s existing tests must stay green after extracting `stackPool`.

- [ ] **Step 4: Verify**

Run: `make cli-wasm cli-sims && cd cli && go test -race ./... && go test -race -tags integration ./cmd/failcraft/... -run 'Calibrat|TestRunAfterCalibrate' && golangci-lint run ./...`
Expected: PASS; this needs Docker and `make services-image`.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Predictions and accuracy on every real run

**Files:**
- Create: `cli/internal/run/predict.go`, `predict_test.go`; `testdata/calibration/accuracy-metrics.json` (`{"metrics":["orders_confirmed","sell_out_s","ok","sold_out","limit_exceeded","payment_failed","client_failures","latency_p50_ms","latency_p99_ms","retries_checkout","errors_40001","errors_timeout","peak_queue_depth","peak_db_connections"]}`; checks are added as `check:<id>`)
- Modify: `cli/internal/run/run.go` (`Options.Profile`, `Options.Warn`, a prediction step between building `rf` and publishing `Done`), `cli/internal/run/metrics.go` (`PredictionUpdate`), `cli/cmd/failcraft/run.go` (`--profile`, `printPredictions`), `cli/cmd/failcraft/ui.go` (`runFromUI` resolves `auto`), `cli/cmd/failcraft/run_integration_test.go`, `run_test.go`

**Interfaces:**
- Consumes: Task 2 (`calibrate.Apply`, `Resolve`, `Ref`, the mirrors), `engine.(*Engine).Run`, `flashsale.Design.IDsOfKind`, `flashsale.MetricID`.
- Produces:

```go
type ModelRun func(ctx context.Context, request []byte) (engine.RunSummary, []json.RawMessage, error) // matches (*engine.Engine).Run
type Value struct { Metric string; V float64 }
var MetricNames []string                                            // equal to accuracy-metrics.json
func Extract(d flashsale.Design, s engine.RunSummary, buckets []engine.BucketSnapshot, durationMS uint64) ([]Value, error) // D5 order, checks last
func Accuracy(predicted, measured float64) float64                  // D3
func Compare(pred, meas []Value) []engine.MetricAccuracy             // measured order; union of names; both 0 dropped; missing = 0
func BucketsOf(updates []json.RawMessage) ([]engine.BucketSnapshot, error) // concatenates every "metrics" update
func Predict(ctx context.Context, run ModelRun, request []byte, p engine.Profile, measured engine.RunFile) ([]engine.Prediction, []string)
func PredictionUpdate(ref engine.ProfileRef, preds []engine.Prediction) json.RawMessage // {"type":"prediction","profile":…,"predictions":[…]}
// Options gains: Profile *engine.Profile (nil → no prediction); Warn func(string) (nil → dropped)
```

- **`Predict`** applies `p` to `params.design`, then runs `engine: "exact"`, then `engine: "flow"`, both with the same seed, duration and options. It builds each prediction from `RunSummary.EngineVersion`, `ResultHash` and `Compare(Extract(pred), Extract(measured))`. Warnings:
  - an exact error → `exact prediction failed: <err>`;
  - a flow error → `flow prediction skipped: <err>`;
  - an `Apply` error → `profile not applied: <err>`, with no predictions.
- **`Execute`** with `o.Profile != nil` sets `rf.Profile = &Ref(*o.Profile)` and `rf.Predictions`. If there is at least one prediction, it publishes `PredictionUpdate` and then `Done`. It never returns an error because of a prediction.
- **`run --profile <auto|published|id|path>`** (default `auto`): resolve per D6, using `fs.ReadFile(simFS, "profiles/published.json")`. Print `prediction profile: <name> (<source>)` on stderr. After the checks, `printPredictions` prints:
  - the header `METRIC  PREDICTED(exact)  MEASURED  ACCURACY`, with flow columns only when there is a flow prediction;
  - one row per metric, accuracy as `83.4%`;
  - the footer `accuracy = 1 − |predicted − measured| / max(|predicted|, |measured|); tracked, not a pass/fail gate`.
- **The local UI** uses `auto`; the API body does not change.

- [ ] **Step 1: Write the failing tests**

```go
func TestAccuracy(t *testing.T)       // (0,0)→1; (100,100)→1; (80,100)→0.8; (100,80)→0.8; (0,5)→0; (-5,5)→0; (-4,-5)→0.8
func TestCompareDropsBothZeroRows(t *testing.T) // pred {ok 90, errors_40001 0}, meas {ok 100, errors_40001 0, sold_out 3} → [{ok 90 100 0.9},{sold_out 0 3 0}]
func TestMetricNamesMatchVectorFile(t *testing.T) // MetricNames == testdata/calibration/accuracy-metrics.json "metrics"
func TestExtractFromModelRun(t *testing.T) // embedded engine, preset 01 + alibaba-2012-mini, seed 2a, 10 s: orders_confirmed == Σ sim_summary.skus[].confirmed; check:oversold > 0; latency_p99_ms > 0; 0 < sell_out_s ≤ 10
func TestPredictIsDeterministic(t *testing.T) // two Predict calls with the embedded engine → reflect.DeepEqual predictions, incl. ResultHash
func TestPredictAppliesProfile(t *testing.T)  // fake ModelRun captures requests; calibrated profile with cap 2 → both captured requests have /params/design/boxes/3/cpu_cores 2; engines "exact" then "flow"
func TestPredictSkipsFailingFlow(t *testing.T) // fake: exact ok, flow error "engine must be \"exact\"" → 1 prediction (exact); warnings == ["flow prediction skipped: …"]
func TestPredictExactFailureKeepsRun(t *testing.T) // fake: both fail → 0 predictions, 2 warnings; Execute-level: run file returned with Profile set and no Predictions, Done published
func TestPrintPredictionsHasNoVerdict(t *testing.T) // output has "80.0%" and the footer; contains none of "PASS", "FAIL", "WARN"
// run_integration_test.go (added)
func TestRealRunCarriesPredictions(t *testing.T) // preset 01 stack: run file Profile.ID "published", Predictions[0].Engine "exact" with ≥ 5 metrics; the published updates contain a "prediction" before the "done"
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `make cli-wasm cli-sims && cd cli && go test -race ./internal/run/... ./cmd/failcraft/... -run 'Accuracy|Compare|MetricNames|Extract|Predict'`
Expected: FAIL (undefined: `Accuracy`).

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Verify**

Run: `cd cli && go test -race ./... && go test -race -tags integration ./cmd/failcraft/... -run 'TestRealRunCarriesPredictions|TestRunTwiceStartsClean' && golangci-lint run ./...`
Expected: PASS.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Calibration tab and profile storage (web)

**Files:**
- Create: `apps/web/components/workspace/calibration-tab.tsx`, `apps/web/lib/workspace/profiles.ts`, `apps/web/test/calibration-tab.test.tsx`, `apps/web/test/fixtures/profile-calibrated.json`
- Modify: `apps/web/lib/workspace/storage.ts` (+ `test/storage.test.ts`), `apps/web/lib/workspace/store.ts` (+ `test/store.test.ts`), `apps/web/components/workspace/workspace.tsx` (the calibration panel renders `CalibrationTab`), `apps/web/test/workspace-shell.test.tsx`, `apps/web/e2e/workspace.spec.ts`, `apps/web/content/docs/run-locally.mdx`

**Interfaces:**
- Consumes: Task 3 (`parseProfile`, `applyProfile`, `PUBLISHED_PROFILE`, `profileSourceLabel`, `fmtDist`, `ProfileError`); `Card`, `Button`, `Badge`; `useWorkspaceTabs`; P3b-1.
- Produces:

```ts
// storage.ts — next Dexie version (P3b-1: version(3)) keeps every existing store and adds profiles: "id, importedAt"
export interface ProfileRecord { id: string; profile: Profile; importedAt: number }
export function saveProfile(r: ProfileRecord): Promise<void>;     // put (same id replaces)
export function listProfiles(): Promise<ProfileRecord[]>;         // newest importedAt first
export function deleteProfile(id: string): Promise<void>;
// profiles.ts
export const MAX_PROFILE_BYTES = 1024 * 1024;
export function readProfileFile(file: File): Promise<Profile>;   // > MAX → ProfileError("This profile is larger than 1 MB."); bad JSON → ProfileError("This file is not valid JSON."); then parseProfile
// store.ts
applyProfile(p: Profile): void;
```

- **`applyProfile` in the store:**
  - `changed === 0` → notice info `"<name>" changes nothing in this design.` and nothing else.
  - Otherwise `withDesign`, `dirty: true` and notice info `` `Applied "${name}": ${changed} ${changed === 1 ? "setting" : "settings"} changed.` `` Results go stale through the existing `isStale`.
- **`CalibrationTab`** layout:
  1. An `h2` "Calibration", then the line: "Create a profile with `failcraft calibrate` on the stack you run locally, then import the file here. Applying a profile changes the design's Postgres settings, so share links keep it."
  2. **Import profile:** a button with a hidden `<input type="file" accept=".json,application/json">`. Errors show in a `role="alert"` element. The input resets after each pick.
  3. One `Card` per profile: published first, then the stored ones. Each card shows:
     - the name and `profileSourceLabel`, plus the badge "published" or "calibrated" (neutral tone);
     - a `<details>` with the parameters (`stmt_time`/`commit_time` via `fmtDist`, `cpu_cores_cap`), the sources as links, and the measurements table (component, metric, concurrency, p50 and p99 via `fmtDuration`, ops/s);
     - the button **Apply to design**, and **Delete** on stored profiles only.
  4. The line "After a real run, its run file shows predicted vs measured: import it in Runs." with **Open Runs** (`setTab("runs")`) and the link **Run locally** → `/docs/run-locally/`. These keep P3b's two empty-state tests valid.
- **Docs:** `run-locally.mdx` gains a "## Calibrate" section with the command lines `failcraft calibrate`, `failcraft calibrate --quick`, `failcraft run --profile <id>`, plus "import the profile file in the workspace's Calibration tab". The section notes that calibration measures the stack that is up, including your own Postgres.

- [ ] **Step 1: Write the failing tests**

```ts
// storage.test.ts
test("profiles round-trip newest first")                 // two records importedAt 1 and 2 → listProfiles ids [b, a]; deleteProfile(b) → [a]
test("upgrading keeps runs and designs")                 // seed the previous version's DB with one design + one run, reopen → both still readable, listProfiles() == []
// store.test.ts
test("applyProfile edits Postgres and notices")          // preset 04 doc + fixture (cap 2) → boxes[3].cpu_cores 2, dirty true, notice 'Applied "<name>": 3 settings changed.'
test("applying the published profile to a preset changes nothing") // notice '"Published defaults" changes nothing in this design.'; doc deep-equal
// calibration-tab.test.tsx
test("lists the published profile")                      // "Published defaults" and "From published benchmarks and docs" visible
test("imports and applies a calibrated profile")         // upload fixture → card appears with "Calibrated on"; click Apply → notice text
test("import shows the profile error and stores nothing") // fixture with sim "other" → alert 'profile is for sim "other", not "flashsale"'; listProfiles() == []
test("a profile over 1 MB is refused")                   // 1 MiB + 1 byte File → alert "This profile is larger than 1 MB."
test("deletes an imported profile")                      // Delete → card gone; published has no Delete button
```

```ts
// e2e/workspace.spec.ts (added)
test("calibration tab imports and applies a profile")    // open /sim/flashsale/?preset=04-conditional-update, tab Calibration, setInputFiles(fixture) → Apply → notice contains "settings changed"; tab Workspace → inspector of pg shows cpu_cores 2
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/storage.test.ts test/store.test.ts test/calibration-tab.test.tsx`
Expected: FAIL (`saveProfile` not exported).

- [ ] **Step 3: Implement.** Format with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write apps/web`.

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH make e2e`
Expected: PASS on Chromium, Firefox and WebKit; P4's crawl, SEO and a11y specs still pass.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Predicted-vs-measured table (`/lab/real/` and imported real runs)

**Files:**
- Create: `sims/flashsale/ui/src/prediction.ts`, `sims/flashsale/ui/test/prediction.test.ts`, `apps/web/components/real/prediction-table.tsx`, `apps/web/test/prediction-table.test.tsx`
- Modify: `sims/flashsale/ui/src/index.ts`, `apps/web/app/lab/real/page.tsx`, `apps/web/e2e/real.spec.ts` (P6a Task 15 files), `apps/web/lib/workspace/storage.ts` (`RunRecord` gains `profile?: ProfileRef; predictions?: Prediction[]`), `apps/web/lib/workspace/files.ts` (`readImport` copies both from the run file; `toRunFile` writes them when present), `apps/web/components/workspace/runs-tab.tsx`, tests `files.test.ts` and `runs-tab.test.tsx`

**Interfaces:**
- Consumes: Task 1 TS types (`Prediction`, `ProfileRef`, `RunUpdate` with `type: "prediction"`), Task 6's wire behaviour (a `prediction` update precedes `done`), `CHECK_LABEL`, the `Dialog`/`Badge`/`Card` components.
- Produces:

```ts
// prediction.ts
export const METRIC_LABEL: Record<string, string>;   // keys exactly accuracy-metrics.json "metrics"
export function metricLabel(metric: string): string; // "check:<id>" → `${CHECK_LABEL[id]} (check value)`; unknown → the raw name
export function fmtMetricValue(metric: string, v: number): string; // *_ms → 1 decimal + " ms"; sell_out_s → 2 decimals + " s"; others fmtCount (check values: up to 3 decimals)
export function fmtAccuracy(a: number): string;      // (a·100).toFixed(1) + "%"
// prediction-table.tsx
export function PredictionTable(p: { profile?: ProfileRef; predictions: Prediction[] }): JSX.Element; // data-testid="prediction-table"
```

- **`METRIC_LABEL`:**

  | key | label |
  |---|---|
  | `orders_confirmed` | Confirmed orders |
  | `sell_out_s` | Sold out at |
  | `ok` | OK replies |
  | `sold_out` | Sold-out replies |
  | `limit_exceeded` | Limit-exceeded replies |
  | `payment_failed` | Payment-failed replies |
  | `client_failures` | Client errors and timeouts |
  | `latency_p50_ms` | Latency p50 |
  | `latency_p99_ms` | Latency p99 |
  | `retries_checkout` | Checkout retries |
  | `errors_40001` | Serialization failures (40001) |
  | `errors_timeout` | Database timeouts |
  | `peak_queue_depth` | Peak checkout queue |
  | `peak_db_connections` | Peak DB connections |
- **The table:**
  - Caption: "Predicted vs measured".
  - Badges, as text: "measured (real)"; "exact (modelled)"; and "estimated (flow)" when there is a flow prediction.
  - The line `Profile: <name> · <source>` (source `published` → "published defaults", `calibrated` → "calibrated").
  - Columns: Metric | Predicted (exact) | [Predicted (flow)] | Measured | Accuracy (exact) | [Accuracy (flow)]. The rows are the union of metric names in the exact prediction's order.
  - An accuracy cell shows the percentage text plus a 48 px bar in `bg-gray-*` / accent tokens only.
  - Footnote: "Accuracy = 1 − |predicted − measured| ÷ the larger of the two. It is tracked, not a pass/fail gate."
  - Empty predictions → "This run file has no prediction."
- **`/lab/real/`:** the `onUpdates` handler stores the `prediction` update. After `done`, the page renders `PredictionTable` below the checks.
- **Runs tab:** a row whose record has `mode === "real"` gets an **Accuracy** button that opens a `Dialog` with `PredictionTable`. A real run without predictions shows the dialog's empty state.

- [ ] **Step 1: Write the failing tests**

```ts
// prediction.test.ts
test("labels cover the accuracy metrics")      // Object.keys(METRIC_LABEL) equals accuracy-metrics.json "metrics" (same order)
test("check rows use the check label")         // metricLabel("check:oversold") == `${CHECK_LABEL.oversold} (check value)`
test("formats")                                // fmtAccuracy(0.8344) == "83.4%"; fmtMetricValue("latency_p99_ms", 12.345) == "12.3 ms"; fmtMetricValue("sell_out_s", 1.5) == "1.50 s"
// prediction-table.test.tsx
test("renders rows with labels and accuracy")  // exact prediction {ok 90/100 0.9} → row "OK replies", "90", "100", "90.0%"; badge texts "measured (real)", "exact (modelled)"
test("flow columns appear only with a flow prediction") // no flow → no "Predicted (flow)" header; with flow → header + "estimated (flow)"
test("accuracy cells never use pass/fail colours") // container.innerHTML does not match /\b(text|bg|border)-(red|green|amber)\b/
test("empty predictions show the empty state")  // predictions [] → "This run file has no prediction."
// files.test.ts (added)
test("importing a real run keeps its predictions") // run file with profile + predictions → record.predictions length 1; toRunFile(record) has both keys
test("importing a P6a run file keeps working")     // a real run file without the two keys → record.predictions undefined; no error
// runs-tab.test.tsx (added)
test("a real run opens its accuracy table")        // record mode real with predictions → "Accuracy" → dialog shows "Predicted vs measured"
```

```ts
// e2e/real.spec.ts (added; same page.route mocks as P6a Task 15)
test("real page shows predicted vs measured after done") // the SSE body gains a prediction batch before done → getByTestId("prediction-table") contains "Confirmed orders" and "exact (modelled)"
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/prediction-table.test.tsx test/files.test.ts test/runs-tab.test.tsx`
Expected: FAIL (`./prediction` not found).

- [ ] **Step 3: Implement.** Format with `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write sims/flashsale/ui apps/web`.

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui apps/web && PATH=/opt/homebrew/bin:$PATH make e2e`
Expected: PASS on all three browsers; the `/lab/real/` page stays unlinked and noindex.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Nightly real-vs-model job, accuracy report, docs and full CI

**Files:**
- Create: `cli/cmd/accuracy-report/main.go`, `cli/cmd/accuracy-report/main_test.go`
- Modify: `cli/e2e/helpers_test.go` (P6a Task 17); shared root files, re-read first: `Makefile` (`nightly-real`, `NIGHTLY_DIR`, `.PHONY`), `.gitignore` (`/tmp/`), `.github/workflows/ci.yml` (job `real-mode`), `CONTRIBUTING.md` (section "Calibration and the nightly job")

**Interfaces:**
- Consumes: Tasks 5 and 6 (CLI `calibrate`, `run --profile`, run-file `predictions`), P6a-T17 helpers.
- Produces:
  - **The `runReal` hook.** When `FAILCRAFT_PROFILE` is set, `runReal` passes `--profile <it>`. It always calls `t.Errorf("run file has no exact prediction")` when `rf.Predictions` lacks engine `exact`. When `FAILCRAFT_ACCURACY_OUT` is set, it appends one JSON line (mutex-guarded, `O_APPEND|O_CREATE`, 0600):

    `{"key":"<t.Name()>#<n>","seed","profile":<ProfileRef>,"predictions":[…],"checks":{"<id>":"<status>"}}`

    Here n counts the test's calls from 1.
  - **The report CLI:** `accuracy-report -in <accuracy.jsonl> -history <history.jsonl> -summary <summary.md> [-date YYYY-MM-DD (default today UTC)] [-commit <sha> (default $GITHUB_SHA)]`.
    - Per record: `mean` = the mean of the exact prediction's `accuracy` values (1.0 when it has no rows).
    - It appends `{"date","commit","profile":{"id","source"},"runs":[{"key","mean","metrics":{"<metric>":accuracy}}]}` to the history.
    - **`summary.md` layout:**
      - `# Real vs model accuracy (<date>)`;
      - the line `Tracked, not a gate (spec §8.9). Profile: <id> (<source>).`;
      - the table `| run | mean accuracy | previous night | change |`. "previous night" is the same key in the last history line before this one, else `—`. "change" is in points with a sign, e.g. `+30.0 pts`.
      - the table `| run | metric | predicted | measured | accuracy |` with the 10 lowest rows.
    - **Exit codes:** 0 for any accuracy values; 1 only when `-in` is missing, empty or unparseable, or when a record has no exact prediction (`record <key>: no exact prediction`).
  - **Makefile.** `N` sets the nightly environment: its own home and its own Compose project, never the owner's `failcraft-flashsale`.

    ```make
    NIGHTLY_DIR ?= $(CURDIR)/tmp/nightly
    N = FAILCRAFT_HOME="$(NIGHTLY_DIR)/home" FAILCRAFT_PROJECT=failcraft-nightly
    nightly-real: cli services-image
    	mkdir -p "$(NIGHTLY_DIR)" && rm -f "$(NIGHTLY_DIR)/accuracy.jsonl"
    	$(N) ./bin/failcraft up flashsale --design 4 --yes --no-ui
    	$(N) ./bin/failcraft calibrate flashsale --quick --out "$(NIGHTLY_DIR)/profile.json"; s=$$?; \
    	  $(N) ./bin/failcraft down --purge --yes; exit $$s
    	cd cli && FAILCRAFT_PROFILE="$(NIGHTLY_DIR)/profile.json" FAILCRAFT_ACCURACY_OUT="$(NIGHTLY_DIR)/accuracy.jsonl" \
    	  go test -tags e2e -count=1 -timeout 45m ./e2e/...; gate=$$?; \
    	  go run ./cmd/accuracy-report -in "$(NIGHTLY_DIR)/accuracy.jsonl" -history "$(NIGHTLY_DIR)/accuracy-history.jsonl" \
    	    -summary "$(NIGHTLY_DIR)/summary.md" || exit 1; exit $$gate
    ```

    Accuracy is recorded even when the key-effect gate fails, and the target's exit status is the gate's.
  - **ci.yml, job `real-mode`** (keep its triggers, its 60-minute limit and its setup steps).
    - Replace `make cli-assets services-image go-integration e2e-real` with these steps, in order:
      1. `actions/cache/restore@v4` (`path: ${{ runner.temp }}/nightly/accuracy-history.jsonl`, `key: accuracy-history-${{ github.run_id }}`, `restore-keys: accuracy-history-`);
      2. `make cli-assets services-image go-integration`;
      3. `make nightly-real NIGHTLY_DIR="${{ runner.temp }}/nightly"`;
      4. `if: always()` → `cat "${{ runner.temp }}/nightly/summary.md" >> "$GITHUB_STEP_SUMMARY"`;
      5. `if: always()` → `actions/cache/save@v4` with the same path and key;
      6. `if: always()` → `actions/upload-artifact@v4` (`name: accuracy-${{ github.run_id }}`, `path: ${{ runner.temp }}/nightly/`, `retention-days: 90`, excluding `home/`).
    - No other job changes. No secrets and no new permissions.
  - **CONTRIBUTING.md:**
    - what `failcraft calibrate` measures (D8), that it measures the stack that is up, and where profiles live;
    - D3's formula, and that accuracy is never a gate;
    - `PATH=/opt/homebrew/bin:$PATH make nightly-real` reproduces the CI job on a laptop with Docker or OrbStack;
    - the Extension contract (D11), including "pod startup is P8's, on an isolated kind cluster with its own `KUBECONFIG` under `tmp/`".

- [ ] **Step 1: Write the failing tests** (`main_test.go`, calling `run(args []string, stdout, stderr io.Writer) int`)

```go
func TestReportAppendsHistory(t *testing.T)            // 2 records → exit 0; history gains 1 line with 2 runs; summary.md has "# Real vs model accuracy (2026-12-01)" and both keys
func TestReportComparesWithPreviousNight(t *testing.T) // history line with key K mean 0.5; today K mean 0.8 → summary row contains "50.0%", "80.0%" and "+30.0 pts"
func TestReportNeverGatesOnAccuracy(t *testing.T)      // every accuracy 0 → exit 0
func TestReportFailsWithoutExactPrediction(t *testing.T) // a record with only a flow prediction → exit 1, stderr "record K: no exact prediction"
func TestReportFailsOnEmptyInput(t *testing.T)         // missing file → 1; empty file → 1
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cd cli && go test -race ./cmd/accuracy-report/...`
Expected: FAIL (no Go files / undefined `run`).

- [ ] **Step 3: Implement** the report, the helper hook, and the Makefile, `.gitignore`, `ci.yml` and CONTRIBUTING edits. Compile-check the e2e package with `cd cli && go vet -tags e2e ./e2e/...`.

- [ ] **Step 4: Verify (nothing else runs beside this step)**

1. `make go-test go-lint`. Expected: PASS for both modules.
2. `cargo test --locked -p failcraft-registry --test golden`. Expected: PASS, with goldens unchanged across all of P7.
3. `PATH=/opt/homebrew/bin:$PATH make nightly-real` with Docker or OrbStack running. Expected:
   - exit 0;
   - `tmp/nightly/profile.json` has `"source": "calibrated"`;
   - `tmp/nightly/accuracy.jsonl` has one line per `runReal` call;
   - `tmp/nightly/summary.md` lists `TestPreset1Oversells#1` and the other definition-of-done runs;
   - `docker compose -p failcraft-nightly ps -q` prints nothing.
   Paste summary.md into the report.
4. Manual: `./bin/failcraft up flashsale --design 1`, then `./bin/failcraft calibrate --quick`, then click **Run** in the opened UI. Expected: after the checks, "Predicted vs measured" appears with "Profile: Calibrated on …", "measured (real)" and "exact (modelled)". Then `./bin/failcraft down --purge --yes`.
5. `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0.

- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

There is one shared working tree. "Parallel" means: disjoint files, no interface dependency, and neither task's commands compile or read what the other is editing.

| Group | Tasks | Why it is safe | Constraint |
|---|---|---|---|
| G1 | **1** alone | It edits `schema/` and regenerates TS, which every other lane compiles | In a Rust-lane gap (gate table), after P6b Task 1 |
| G2 | **2 ∥ 3** | `cli/` + `testdata/calibration` vs `sims/flashsale/ui`; both need Task 1 | Task 3 reads Task 2's vector files, so start Task 3 after Task 2's Step 1 has written them |
| Go chain | **2 → 4 → 5 → 6** | All in the `cli` module; 4 and 5 share `internal/calibrate`; 5 and 6 share `cmd/failcraft/run.go` | Needs P6b complete in `cli/`; no P6c task in `cli/` meanwhile |
| Web chain | **3 → 7 → 8** | All edit `sims/flashsale/ui` or `apps/web` and run `make e2e` | 7 needs P3b Tasks 6/7/11; 8 needs P6a Task 15 |
| — | **Go chain ∥ Web chain** (after Task 2's Step 1) | Go vs TypeScript; no shared files | Neither beside P6a Tasks 15/17, P3b Task 12 or any other lane's `make e2e`/`make ci` |
| Last | **9** alone | Runs `make go-test go-lint`, `nightly-real` and `make ci` | Needs 5, 6, 8 and P6a Task 17 |

**Not parallel, although files are disjoint:**

- Task 1 beside any task that builds the Rust workspace or wasm (P5, P2b/P2c/P2d, P3b Tasks 1–2/12, the CLI lane's `make cli-wasm`, any `make e2e` or `make ci`).
- Any two tasks in the `cli` module, because `go test ./...` and golangci-lint cover the whole module.
- Any two `apps/web` tasks.
- Anything beside Task 9.

## Self-review notes

- **Spec coverage (§8.9):**

  | Requirement | Where |
  |---|---|
  | `failcraft calibrate` micro-benchmarks | Tasks 4–5 over P6b's hooks, D8 |
  | Postgres conditional-update latency vs concurrency | `conditional_update_ns` at 3–6 concurrencies |
  | Lock-hold times | `lock_hold_ns` |
  | fakepay overhead | `overhead_ns` |
  | Profile file importable into the live site and local UI | Tasks 1, 2, 7 (same export) |
  | Default profiles with sources | D10, Task 1 |
  | Predicted vs measured after every real run, with per-metric accuracy | Tasks 6, 8 |
  | "Calibrate on isolated components, validate on the whole system" | D7: one component per hook under the run lock; D12: whole-system nightly runs |
  | Accuracy always shown, tracked nightly, never a gate | Review Focus 1, Task 9 |
  | Nightly fails on a lost key effect | P6a definition-of-done suite inside `nightly-real` |
  | §8.5 profile with method, date and machine | `Profile.method/created/machine` |
  | §8.5 run file "calibration profile reference" | `RunFile.profile` |

  Valkey, Kafka, RabbitMQ and pod startup are absent because those real boxes do not exist yet. D11 and the gate's per-box task rule cover them.
- **Type consistency:**
  - `Measurement` has one JSON shape in Rust (Task 1), Go (`engine.Measurement`, aliased by P6b's package, Task 2) and TS (generated).
  - `MetricAccuracy.metric` and `accuracy-metrics.json` are shared by Tasks 6 and 8.
  - `ProfileRef`/`Prediction` field names are identical in all three languages.
  - The `Validate` messages are the same strings in Tasks 2 and 3 through `invalid-profiles.json`.
- **Proportion:** nine tasks for one spec section and four surfaces (format, CLI, web, CI). Code blocks are signatures, test names and assertions only, and the Makefile recipe whose exit-status logic is the decision.
- **Risks:**
  - P6b's hooks are planned, not landed, so the names may shift; the "Assumed contracts" table says where to adapt.
  - The published profile's numbers have no cited benchmark (D10 ruling).
  - Real-vs-model latency will read low until the model gets a network-RTT slot, and the Docker published-port path adds bias (D2, D7 `ponytail:`). That is visible, and by design it is not a failure.
