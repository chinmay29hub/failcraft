# Failcraft P5: Flow Engine for Giant Scale — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship engine kind `"flow"` for sim `"flashsale"`: a deterministic, time-stepped fluid/queueing model of every P2a box. It outputs per-box throughput, utilisation, queue length, approximate latency percentiles and **estimated** correctness checks with a stated uncertainty. A cross-validation suite holds it to per-metric tolerances against the exact engine at 100k and 1M buyers for every preset. Giant Double 11-like scenarios run in under 2 s, goldens pin flow runs on every target, and the workspace gets an engine switch with "estimated" labelling on every flow number.

**Architecture:**

- A flow run is an ordinary `Engine<M>` from `failcraft-engine-core`. The model `FlashSaleFlow` has one event type, `Tick { k, digest }`, fired every `dt`. So `result_hash`, `output_hash`, buckets, truncation, the worker protocol, wasm and the golden harness all work unchanged.
- A new sim-agnostic crate `failcraft-engine-flow` (`engine/flow`, the spec §8.2 "engine-flow (fluid/queueing solver)") holds the numerical primitives: distribution moments and quantiles, stratified probes, a fluid FIFO station with patience and a stationary-queueing correction, delay lines, carry rounding and estimate intervals.
- The FlashSale flow model lives in `sims/flashsale/model/src/flow/` (spec §8.2: "boxes (exact + flow)"). It reuses the exact model's validation, `Topology`, metric handles (same metric IDs) and Postgres transaction programs, so the two engines cannot drift on structure.
- The registry dispatches on `RunRequest.engine`. Checks reuse the `Check` type with `estimate: true` plus a new optional `uncertainty` interval.

**Tech Stack:** Rust 1.99.1 (edition 2024), serde + schemars 1.2, libm 0.2, hdrhistogram 7.6 (all already locked). Next.js 16, React 19, Vitest 5, Playwright 1.65 through the existing harness. Node 26.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §4 (goal 4, anti-goal "presenting modelled numbers as real benchmarks"), §6.2 step 8, §7.5 ("Flow-engine checks are estimates with stated uncertainty"), §7.7 ("Exact and flow engines: every valid design"), §8.3 item 3, §8.4 (flow engine, cross-validation, determinism, performance targets), §8.6 (Compare: any mix of exact, flow and real). **Roadmap:** [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md), row P5. **Prior plans (conventions and landed contracts):** [P2a](2026-11-29-failcraft-p2a-flashsale-core.md), [P3a](2026-11-29-failcraft-p3a-workspace.md), [P4](2026-11-29-failcraft-p4-site-content.md).

**Scope note: later boxes.** The P2b and P2d plans hand their boxes' flow models to P5 ("P5: flow-engine models of the P2b boxes"; "P5: flow models of these boxes"). This plan specifies every P2a box in full (Tasks 3–8). It covers the P2b and P2d kinds with family-level decisions (F15) and two gated tasks (8b, 8c) that the reconciler sharpens once those phases close. P2c's edge boxes are not planned yet; when the P2c plan is written it must say whether P5 or P2c owns their flow models. Until a kind has a flow arm, the exhaustive match (Task 3) makes a design using it fail on the flow engine with `<box-id>: no flow model for kind <kind> yet`, never silently.

**Out of scope:**

- Calibration profiles and predicted-vs-measured (P7). The flow engine takes the same design parameters as the exact engine.
- Compare-tab overlays (P3b) and experiment sweeps (P10). Both read `request.engine` and the labels this plan adds; they need nothing else from P5.
- Request tokens for flow runs. The flow engine tracks rates, not requests, so P3b's token overlay shows none for a flow run.

## Execution gate

Reconciled on 2026-11-30 against the landed P1 + fix wave, P2a (closed with its fix wave), P3a (all tasks) and P4. The names in "Landed API" below are verified in the tree.

- **If P2b or P2d has landed before P5 starts** (the lanes ledger runs P5 after P2b), the P5 reconciler first re-checks every name in "Landed API". P2b moves `postgres.rs` into `sql/` and generalises truth to claims (P2b D3), so `program`, `Step`, `TxnKind` and the truth fields may have new homes. The reconciler fixes those names in this plan, then sharpens Tasks 8b/8c against the landed code.
- **Order:** Tasks 8b and 8c run after Task 8 and before Task 9, so calibration, cross-validation and goldens cover them. If a phase closes only after P5's Task 9 has run, run its task (8b or 8c) then, re-run `make xval`, and regenerate only the flow golden files, with "new box kinds" as the documented reason.
- Task 3's exhaustive match will not compile until each new kind has an arm (a real flow model or the explicit "no flow model yet" error arm), which forces the reconciliation.
- P5 never edits a box's exact semantics. If an exact behaviour looks wrong, report it under "Rulings needed"; do not change it.

## Landed API used by this plan (verified 2026-11-30)

| Item | Landed shape |
|---|---|
| Engine | `Engine::new(model, seed, sim, engine_version, opts)`; `Model { type Event: Traceable; init; handle; sim_summary }`; `Ctx::{now, schedule_at, schedule_in, metrics}`; events at `t >= opts.end` never fire; `metrics.advance_to(now)` runs before each `handle`, so anything recorded in a handle lands in the bucket holding `now` |
| Metrics | `Metrics::{counter, gauge, histogram, inc, set_gauge, observe_ns}`; histograms are `hdrhistogram::Histogram<u64>`, 3 significant figures |
| Hashing | `splitmix64`, `fnv1a64` (engine-core) |
| `EngineKind` | `schema/src/run.rs`: `Exact`, `Flow` (already in the schema and in TS as `"exact" \| "flow"`); `RunMode` in `run_file.rs` already has `Flow` |
| Registry | `engine/registry/src/lib.rs`: `SIMS: &[(&str, Build)]`, `type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>`; `buyer_schedule`, `real_summary`, `create_runner` |
| FlashSale build | `sims/flashsale/model/src/lib.rs`: `build(req, opts, engine_version) -> Result<Engine<FlashSale>, String>`; `parse_and_validate(req) -> Result<(FlashSaleParams, Topology), String>` rejects every engine but exact with `engine must be "exact" for sim flashsale` |
| Validation | `validate(p: &FlashSaleParams) -> Result<Topology, String>` in `validate.rs`; caps `MAX_BUYERS = 5_000_000` and `MAX_ATTEMPTS_TOTAL = 20_000_000` (exact memory), `MAX_CLIENT_ATTEMPTS = 10`, at most one postgres box |
| Topology | `Topology { buyers, checkouts: Vec<CheckoutTopo{box_ix, cfg, store, payment}>, stores: Vec<(usize, PostgresConfig)>, payments: Vec<(usize, PaymentConfig)>, lbs: Vec<LbTopo{box_ix, algorithm, targets: Vec<Target>}>, front: Target, box_ids }`; `Target::{Lb(usize), Replica{checkout, replica}}` |
| Programs | `postgres.rs`: private `enum Step`, `fn program(&StockStrategy, TxnKind) -> &'static [Step]`, `Step::locks_row`; `TxnKind::{Purchase, Restore, Confirm}` in `entities.rs`; `Outcome::{Ok, SoldOut, PaymentFailed, LimitExceeded, Error}` |
| Metric handles | `metrics.rs`: `Handles::register(ctx: &mut Ctx<Event>, topo, sku_ids)`; index constants `TIMEOUT`, `SERIALIZATION`, `DB_TIMEOUT`, `TOO_MANY_CLIENTS`, `UNIQUE_VIOLATION`, `CAPTURED`, `FAILED`, `PAY_TIMEOUT`; `outcome_ix(Outcome)` |
| Checks | `checks.rs`: `evaluate(&CheckFacts) -> Vec<Check>` (exact + real); `Check { id, status, value, witnesses, estimate }` (`estimate` skipped when false) |
| Tests | `sims/flashsale/model/tests/common/mod.rs`: `try_build`, `run -> Run { engine, summary, counters, buckets }`, `request(design, scenario, seed, duration_ms)`, `tiny(strategy, isolation)`, `with_pay`, `set(&mut Value, ptr, Value)`, `preset(name)`, `scenario_file(name)`, `testdata(rel)`, `summary(&Run)` |
| Goldens | `engine/registry/tests/golden.rs` runs every case of every `testdata/goldens/*.json`; `make goldens` rewrites the four result fields. JS: `packages/engine-wasm/test/determinism.test.ts`, `packages/engine-client/test/client.test.ts`, `apps/web/e2e/determinism.spec.ts` replay every case |
| UI package | `sims/flashsale/ui/src/presets.ts`: `presetRequest(id, scenario)` sets `engine: "exact"`; `SCENARIOS`, `DEFAULT_SCENARIO`, `RUN_OPTIONS`. `results.ts`: `parseSummary`, `CHECK_LABEL`, `checkValue`, `witnessGroups`. `metrics.ts`: `selectStats`, `nodeLines`, `Stat` |
| Web | `apps/web/lib/workspace/doc.ts` `parseDoc` throws `request.engine must be "exact"`; `load.ts` `docFromPreset(id, scenario)`; `store.ts`; `components/workspace/{title-row,runs-tab}.tsx`; `components/workspace/results/{checks-panel,stat-cards,events-panel}.tsx`; `app/scenarios/page.tsx`; docs MDX in `apps/web/content/docs/` rendered with `defaultMdxComponents` |

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task's last step is: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** every JS command (pnpm, node, npx, and `make` targets that run JS) runs as `PATH=/opt/homebrew/bin:$PATH …` (Node 26). If an RTK hook condenses or garbles a result, re-run it as `rtk bypass <cmd>`.
- **Cloud and Kubernetes:** P5 has no Kubernetes or cloud work. Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d` or `minikube`, and never read or write `~/.kube`, `KUBECONFIG` or `~/.config/gcloud`: the owner is logged into company accounts. If any later change truly needs a cluster, stop and report BLOCKED; such work must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/`, never `~/.kube`.
- **Dependencies:** no new third-party crates or npm packages. `failcraft-engine-flow` depends only on `failcraft-schema` and `libm`. `Cargo.lock` gains only the `failcraft-engine-flow` entry and the new path-dependency edges. Licence: Apache-2.0.
- **Formatting:** before reporting, run `cargo fmt -p <each crate you touched>` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the JS/TS/JSON paths you touched>`. Biome formats `testdata/**/*.json`. Scope both to your own paths.
- **Determinism (spec §5, §8.4):** "the same design, scenario, seed and engine version must give identical results in every browser and in the CLI". Every flow run must give an identical `result_hash` and `output_hash` natively, in wasm (Node) and in Chromium, Firefox and WebKit.
  - The virtual clock stays integer nanoseconds. Inside one tick, the flow maths may use `f64` seconds for durations and rates, never for the clock.
  - Use `libm` for every transcendental function. A root `clippy.toml` (Task 1) bans the `f64`/`f32` std methods (`exp`, `ln`, `powf`, `powi`, `sin`, `cos`, `mul_add`, …), so clippy enforces this.
  - Only IEEE-exact `f64` operations otherwise (`+ − × ÷`, `sqrt`, `floor`, `ceil`, `round`, `min`, `max`, comparisons). Sum in a fixed order (`Vec` order). No `HashMap`/`HashSet` iteration.
  - A flow run's buckets and `sim_summary` never depend on the seed; only the summary's `seed` field (and so `output_hash`) does.
- **Goldens:** the existing `testdata/goldens/toy-*.json` and `flashsale-presets.json` must not change in any P5 task. Every Rust task's verification runs `cargo test --locked -p failcraft-registry --test golden` *without* `make goldens`. New flow golden files appear only in Tasks 10 and 11. Any later change to a golden needs a documented reason in the task report and a ledger ruling. Per ruling P2a-34, the engine version is not bumped for golden changes before release.
- **Metric IDs:** the flow model registers its metrics through the exact model's `Handles::register`, so both engines emit the same IDs. Never invent a flow-only name for something the exact engine measures.
- **Labels of origin (spec §4):** "Every number must show where it came from: _exact (modelled)_, _estimated (flow)_ or _measured (real)_." Every flow number in the UI carries an "estimated" label (Tasks 12–14).
- **Tolerances:** the cross-validation tolerances live only in `testdata/xval/flashsale.json` (Task 9). A task may tighten a tolerance freely. Widening one, or moving a metric to "known gaps", needs a controller ruling that records the measured error and the reason. Never change the exact engine to make cross-validation pass.
- **Performance (spec §8.4):** "Any scenario, flow engine ≤ 2 s". This holds through `MAX_FLOW_TICKS = 200_000` (Task 3) and is checked by `make perf` (Task 11).
- **Inputs:** no new engine input types. The flow engine takes the same `FlashSaleParams`. Every invalid input yields `Err(String)` naming the box id; `build_flow` never panics.
- **Exhaustive boxes:** flow code that matches on `BoxConfig` (or the validator's `Kind`) has no `_ =>` arm, so every new box kind must get a flow arm.
- **Allocation:** after `init`, a flow tick allocates nothing except the amortised growth of buffers created at init (`Fifo`, scratch `Vec`s).
- **Concurrency (one shared working tree):** see Parallel groups. Shared root files (`Cargo.toml`, `Makefile`, `CONTRIBUTING.md`, `DESIGN.md`, `pnpm-lock.yaml`): re-read right before editing, make minimal targeted edits, never rewrite.

## Review Focus

These are the inputs most likely to hurt a real user that no feature test would naturally exercise. Each has a pinned test in the owning task.

1. **The exact engine fed a giant scenario** (a giant deep link edited back to exact, a share link, a hand-edited buyer count above 5,000,000). The user expects one clear error that names the flow engine; the UI never switches engines by itself. Tests: Task 3 `exact_rejects_giant_with_flow_hint`; Task 13 `giant scenario on the exact engine shows the flow hint`.
2. **Reading an estimate as an exact count.** Every flow number must be labelled: the engine badge, the check rows (≈ value plus the 90% interval), the stat cards, the canvas node lines, the Runs tab, and text for screen readers (not colour or a glyph alone). Tests: Task 12 `estimated stats and checks are marked`; Task 13 `flow run labels every number as estimated`; Task 14 e2e `flow run is labelled estimated`.
3. **Degenerate and extreme flow inputs:** stock 0, one buyer, no payment link, `fail_prob` 1.0, a 1 ms client timeout, `u32::MAX` buyers, stock 2^53 − 1, the flow duration cap. Expect finite gauges, counters ≤ 2^53 − 1, defined checks, and a run that finishes. Tests: Task 8 `flow_degenerate_scenarios_are_defined`, `flow_extreme_inputs_stay_finite`; Task 3 `flow_duration_cap_boundary`.
4. **Switching engines in a live workspace:** results go stale, a share link keeps the engine, stored runs keep their own engine label, and an old exact document loads unchanged. Tests: Task 13 `setEngine marks results stale and keeps the doc otherwise identical`, `share link round-trips engine flow`, `runs tab names each run's engine`.
5. **Unstable fixed points at the overload edge:** the lagged thread-hold and lock-wait coupling oscillates or blows up when offered load sits just above capacity, giving negative masses or a sawtooth throughput. Expect monotone cumulative counters and non-negative backlogs in every tick. Test: Task 5 `flow_overload_edge_is_stable`.

A sixth case: cancelling a giant flow run in the browser must stop promptly, because ticks are ordinary events stepped in worker-sized chunks. Test: Task 14 e2e `a giant flow run can be cancelled`.

---

## Flow model decisions (F1–F14)

These are the decisions an implementer cannot make alone. Each task cites the ones it implements. "Mass" means an expected number of requests (an `f64`).

**F1. Run shape.**
- `FlashSaleFlow: Model` with `type Event = FlowEvent`, where `enum FlowEvent { Tick { k: u32, digest: u64 } }`. `trace_key = splitmix64(u64::from(k)) ^ digest`.
- `init` registers the metrics, sets the initial gauges and schedules `Tick { k: 0, digest: 0 }` at t = 0. `handle` integrates `[k·dt, (k+1)·dt)`, records metrics, then schedules `Tick { k: k + 1, digest }` at `(k+1)·dt`. Here `digest = fnv1a64` over the little-endian bytes of `f64::to_bits` of the state vector (every station backlog, row value, truth, created, confirmed, restored, and every `Carry` total, in a fixed order).
- **dt ladder:** `DT_LADDER_MS = [1, 2, 5, 10, 20, 50, 100]`. `dt_ms(duration_ms)` is the smallest rung with `⌈duration_ms / dt⌉ ≤ MAX_FLOW_TICKS = 200_000`. `events_processed = ⌈duration_ms / dt_ms⌉`.
- **Flow duration cap:** `MAX_FLOW_DURATION_MS = 20_000_000` (200,000 ticks of 100 ms). Error: `duration_ms must be ≤ 20000000 for the flow engine`.
- The seed is not read by the model.

**F2. Numbers.**
- **Counters** go through `Carry`: it accumulates `f64` mass and emits `floor(total) − emitted` each tick, so bucket sums equal the rounded cumulative mass.
- **Histograms** get the tick's integer count from a `Carry`, then split it over the `PROBES` probe values with `split_count(n, j) = ⌊(j+1)n/J⌋ − ⌊jn/J⌋`, recorded with `Metrics::observe_ns_n` (Task 1).
- **Gauges** are set from `f64` state directly.

**F3. Distributions and probes.**
- For `Dist`: `mean_s`, `scv` (variance / mean², 0 for a zero mean), `quantile_s(u)`, `cdf_s(t)`:
  - constant `ns`: mean ns, scv 0, quantile ns, cdf a step at ns;
  - uniform `[a, b]`: mean (a+b)/2, variance (b−a)²/12, quantile a + u(b−a), cdf linear;
  - exponential `m`: mean m, scv 1, quantile −m·ln(1−u), cdf 1 − e^(−t/m);
  - log-normal (median m, σ): mean m·e^(σ²/2), scv e^(σ²) − 1, quantile m·e^(σ·Φ⁻¹(u)), cdf Φ(ln(t/m)/σ).
- `Φ(x) = 0.5 · libm::erfc(−x / √2)`. `Φ⁻¹` is Acklam's rational approximation followed by one Halley refinement step using `libm::erfc` (absolute error < 1e−12 on (1e−12, 1 − 1e−12)).
- **Probes:** `PROBES = 32` stratified points. Stage `s` uses `probe_u(s, j) = (((j·M[s mod 8] + s) mod 32) + 0.5) / 32` with `M = [1, 5, 9, 13, 17, 21, 25, 29]` (odd, so a bijection mod 32). Summing stage quantiles with these permutations gives a deterministic Latin-hypercube sample of a multi-stage sojourn.

**F4. Station (fluid FIFO + stationary correction).** For `c` servers, mean service `S`, service scv `cs²`, tick length `dt`, inflow `a` (mass this tick) and optional patience `P`:
- `μ = c / S` (per second); capacity this tick `cap = μ·dt`.
- `reneged = max(0, backlog + a − cap − μ·P)` when there is a patience (mass that would wait longer than `P` leaves after waiting `P`); otherwise 0.
- `served = min(backlog + a − reneged, cap)`; `backlog' = backlog + a − reneged − served`.
- `ρ = min(a / cap, RHO_MAX)` with `RHO_MAX = 0.98`; `ρ = 0` when `cap = 0` or `a = 0`. `busy = served·S/dt` (servers in use).
- **Wait distribution:** `fluid_s = backlog' / μ`. When `backlog' > 1e−9`, the stationary term is off (`p_wait = 0`). Otherwise use Sakasegawa: `p_wait = ρ^(√(2(c+1)) − 1)` and `cond_mean_s = S · (1 + cs²) / 2 / (c·(1 − ρ))`.
  - `survival(t) = 1` for `t < fluid_s`, else `p_wait · e^(−(t − fluid_s)/cond_mean_s)`.
  - `quantile(u) = fluid_s + cond_mean_s · ln(p_wait / (1 − u))` when `u > 1 − p_wait`, else `fluid_s`.
  - `mean = fluid_s + p_wait · cond_mean_s`.
- Arrivals are taken as Poisson (ca² = 1). Servers may be fractional.

**F5. Client (the buyers box).** `N = buyers.count`, `W = window`.
- **First sends:** `N·(G(t₁) − G(t₀))` per tick, with `G(t) = (1/J) Σ_j F_arr(t − think.quantile(probe_u(0, j)))`.
  - spike: `F = 1 − (1 − t/W)²` on [0, W];
  - uniform: `F = t/W`;
  - waves: `Σ_k share_k · F_spike(t − k·(W + gap))`, where `share_k` = (count of `i < N` with `i mod count = k`) / N.
  - These are the exact model's D1 arrival laws.
- **Fairness class:** `t_cut` solves `N·G(t_cut) = stock₀` (SKU 0's initial stock), by 64 bisection steps on [0, horizon]. Mass sent before `t_cut` is **early**, the rest **late**. Retries and double clicks inherit their buyer's class: every mass carries an `early` share.
- **Double clicks:** `double_click_prob` × first sends, delayed by the `double_click_delay` probes (1/J of the mass per probe). They never retry and reuse the key.
- **Tries:** try index `a ∈ 0..max_attempts` (0 is the first try).
  - **Error:** the client retries with try a+1 after the buyer backoff for retry number a+1 (none: 0; fixed: ms; exponential: `min(cap, base·2^a)`; full jitter: uniform on [0, that bound], spread over the probes). The last try's error is final.
  - **Client timeout:** the request reaches the client's `timeout_ms` before its response. It is recorded with latency = `timeout_ms` (censored, as in the exact engine) and retried like an error.
  - **Replay or full:** with idempotency on, a retry after a timeout is a **replay**. It takes a thread for zero time and returns the outcome mix of first tries completed this tick, errors excluded. A retry after an error is a **full** try, because the key was dropped (P2a D8). With idempotency off, every resend is a full try.
  - *Ponytail:* replays that wait for an in-flight original are not modelled (thread occupancy is under-counted by at most the double-click share). Upgrade path: hold the replay for `max(0, h̄ − elapsed)`.
- **Timeouts and the FIFO:**
  - Sends join the checkout's thread `Fifo` as chunks tagged with their send tick. The send tick is quantised to `max(1, timeout_ticks / 100)` ticks, which bounds the chunk count at 1% timeout resolution.
  - Every tick, chunks whose send tick + timeout has passed while still queued time out (a cursor walks the FIFO monotonically).
  - When a chunk starts service after waiting `w`, the fraction of its hold-time probes with `w + h_j > timeout` times out; the rest respond with latency `w + h_j`.
  - Client outcome counters are recorded at service start (a shift of at most one hold time; latency values are exact per probe). The server keeps working on timed-out mass (P2a D3).

**F6. Routing and checkout.**
- **Load balancer shares:** `round_robin` splits equally over its `targets` list (each checkout replica is one target; a nested LB is one target). `least_conn` and `p2c` split in proportion to the thread count behind each target. *Ponytail:* algorithm differences under load are not modelled.
- **Replica groups:** one group per checkout. Its stations model **one** replica (`threads_per_replica` servers, `pool_size` connections) fed `share / replicas`. Per-box metrics multiply by `replicas`.
- **Thread station:** service time = the mean thread hold `h̄` from the previous tick (one-tick lag). `h̄` is the outcome-weighted mean of the path times:
  - purchase path: pool wait + pre-lock statements + app + lock wait + lock hold;
  - then for an order with payment: `E[min(L, deadline)]` + pool wait + confirm (or restore) transaction;
  - plus the expected checkout-retry backoff.
  - Replays hold 0.
- **Hold probes for client latency:** stages (pool wait, app, lock wait, payment latency capped at the deadline) via F3 permutations, plus the deterministic remainder.
- **Pool station:** `pool_size` servers per replica, patience = `db_timeout_ms` (P2a D6: "`db_timeout_ms` bounds the pool wait").
- **Gate:** with `Σ replicas·pool_size > max_connections`, the effective pool per replica is `max_connections · pool_size / Σ replicas·pool_size`. Pool requests that would wait (`p_wait` + fluid backlog share) fail at once with `too_many_clients` instead of queueing.

**F7. Postgres.**
- **CPU station:** `cpu_cores` servers. Inflow is statement mass; service is the mass-weighted mix of `stmt_time` and `commit_time` (mean and scv). Per-txn statement counts come from walking `program(strategy, kind)`: every `Step` except `App` is a statement, `Commit` uses `commit_time`, and `CountUserOrders` is skipped unless `per_user_limit_check` is `naive`.
- **Row lock station** (SKU 0; one logical stock table, P2a): 1 server. Its service is the hold `H`: the walk of `program()` from the first `locks_row()` step through `Commit`, summing `E[stmt] + W_cpu` per statement, `E[app]` for an `App` step after the lock, and `E[commit] + W_cpu`. A sold-out decision holds for the lock step plus `Commit` only. `cs²` of `H` comes from summing component variances. Patience = `db_timeout_ms` minus the mean pool wait (floored at 0).
- **Decisions at lock outflow.** Let `R` be the row value and `T` the truth:
  - a correct decrement succeeds while `R > 0` (capped so that `R ≥ 0`);
  - otherwise the attempt is sold out, and the sold-out mass while `T > 0.5` adds to `false_sold_out`.
  - With no payment link, a success commits as confirmed (P2a D5).
- **Errors:** reneged lock or pool mass is `errors_total{code="timeout"}`. `40001`, `timeout` and `too_many_clients` re-run the purchase after the checkout backoff (a delay line per checkout and DB try index) up to the checkout `max_attempts`; then the client gets `error`.

**F8. Race windows** (the spec's "expected lost updates from the race-window probability").
- **Window `w`:**
  - READ COMMITTED `naive_rmw` and `optimistic`: from the `Read` to the lock grant, `w = E[app] + W_cpu + W_lock`.
  - REPEATABLE READ and SERIALIZABLE (modelled alike, ruling P2a-3), every strategy: from the first statement's snapshot to the lock grant.
  - READ COMMITTED `select_for_update` and `conditional_update`: no window (re-check), so `w = 0`.
- `λ_c` = this tick's committed row-write rate (decrements + restores, per s). `m = λ_c · w`.
- **READ COMMITTED `naive_rmw`:** the truth moves at the net write rate `ΔT/dt = Σ δ·λ`. The row moves at `ΔR/dt = (Σ δ·λ) / (1 + m)`, because each stale write overwrites the versions it missed. Derivation: each commit sets `R = R(t − w) + δ`, so `dR/dt = Σλδ − λ_c·w·dR/dt`. Orders are created at the full decrement rate while `R > 0`, so `T` can go negative: that is the oversell.
- **Stale fraction** `q = 1 − e^(−m)` (Poisson commits in the window):
  - REPEATABLE READ / SERIALIZABLE: `q` of lock outflow aborts with `40001` and is retried per F7;
  - READ COMMITTED `optimistic`: `q` gets 0 rows and re-runs after the checkout backoff, up to `max_retries`, then `error` (P2a D7). Each re-run counts in `retries_total{box=checkout}`.
- **Restores** use the strategy's restore program with the same rules, retried without a cap (P2a D7).

**F9. Payment and compensations.**
- Each success with a payment link is spread over the latency probes. For probe `L_j`: if `L_j ≤ deadline = min(timeout_ms, payment_window_ms)`, then after `L_j` the share `fail_prob` fails (restore transaction) and the rest captures (confirm transaction). Otherwise, after `deadline` it is a payment timeout (restore), and the non-failed share captures late at `L_j`; late captures add to `late_captures`.
- Confirm needs a pool connection, then CPU (`SetOrder`, `Commit`). It does not touch the row.
- Restore goes through the lock station with the restore program (F7/F8).
- `confirmed` grows when a confirm commits. `restored` grows when a restore commits (`T` and `R` rise per F8).

**F10. Idempotency, per-user limit, duplicates.** Let `p_ok` be the success share of first tries this tick.
- **Idempotency on:** duplicates are structurally 0.
- **Idempotency off, `unique_constraint`:** a full resend whose original succeeded fails its insert with `unique_violation` (`limit_exceeded`), with probability `p_ok`. Duplicates and over-limit stay 0.
- **Idempotency off, `naive`:** a resend that succeeds while its original also succeeded is a duplicate only if the two purchase transactions overlap. `P(overlap) = P(delay < T_txn)`, from the resend delay probes (double-click delay, or timeout + backoff) against the current purchase-transaction sojourn `T_txn`. Otherwise the naive count sees the first order: `limit_exceeded`.
- **Idempotency off, `none`:** every succeeding resend whose original succeeded is a duplicate.
- `over_limit` adds the same mass as `duplicates` when SKU 0 has a `per_user_limit` (a buyer with one extra order). *Ponytail:* buyers with three or more orders count once per extra order.

**F11. Estimated checks.**
- Values (settled state only, as in exact D11):
  - `oversold = max(0, confirmed − initial)`;
  - `undersold = false_sold_out`;
  - `duplicate_orders = duplicates`;
  - `per_user_limit = over_limit`;
  - `payment_order_match = late_captures`;
  - `fairness = early_winners / winners`, or 1.0 when `winners < 1e−9`.
- Every check has `estimate: true`, empty `witnesses`, and `uncertainty: Some({lo, hi})`, a 90% interval:
  - counts: `spread = Z90·√μ + rel·μ`, `lo = max(0, μ − spread)`, `hi = μ + spread`, with `Z90 = 1.6448536269514722`. A structural zero (μ = 0) gives `[0, 0]`;
  - fairness: `spread = Z90·√(p(1−p)/winners) + FAIRNESS_ABS`, clipped to [0, 1].
- `CHECK_REL`: oversold 0.30, undersold 0.50, duplicate_orders 0.30, per_user_limit 0.30, payment_order_match 0.30. `FAIRNESS_ABS = 0.05`. They equal the matching xval tolerances (Task 9 asserts this).
- **Status:** counts are `fail` when `lo ≥ 1`, `warn` when `hi ≥ 1`, else `pass`. Fairness never fails: `warn` below 0.90, else `pass` (P2a-6).
- `witness_events` is empty. `skus[0]` = `{initial, confirmed: round(confirmed), true_remaining: round(T), row_value: round(R)}`. `latency` is the run-level client latency histogram summary.

**F12. Metrics emitted.** Same IDs as the exact engine (P2a Task 11 table, via `Handles`):
- buyers: `requests_total{box,outcome}` (6 outcomes), `retries_total`, histogram `latency_ns`;
- LB: `requests_total{outcome="forwarded"}`;
- checkout: `requests_total{box,outcome}`, `errors_total{box,code}`, `retries_total`, gauge `queue_depth` (thread backlog × replicas), histogram `pool_wait_ns` (pool wait probes);
- pg: `requests_total{outcome=commit|abort}`, `lock_waits_total` (mass that waited), gauges `queue_depth` (CPU backlog + stationary `Lq`), `db_connections` (connections in use), `cpu_busy` (`busy` of the CPU station), histogram `lock_wait_ns{box,sku}` (lock wait probes);
- payment: `requests_total{outcome=captured|failed|timeout}`;
- per SKU: `orders_confirmed_total`, gauges `stock_remaining` (= R), `stock_true` (= T), `oversold_units` (the same definition the exact model uses for this gauge).

**F13. Giant scenarios** (`testdata/flashsale/scenarios/`, plus their setups in `testdata/flashsale/giant.json`). "Double 11-like" means sized from published figures, never a reproduction (spec §7.6). The offered peak of `double11-peak` is sized from "Alibaba 2020: 583k orders/sec peak" (research notes).
- Shared buyer fields, as in the default scenario: `double_click_prob 0.05`, `double_click_delay uniform{50 ms..300 ms}`, `think_time constant{0}`, `retry {max_attempts 3, full_jitter{200, 2000}}`, `timeout_ms 10000`, `payment_window_ms 900000`, `per_user_limit 1`.
- Shared design patch, the "giant fleet" (applied to the preset): `/boxes/2/replicas 2000`, `/boxes/2/threads_per_replica 64`, `/boxes/2/pool_size 16`, `/boxes/3/max_connections 32000`, `/boxes/3/cpu_cores 128`.

| id | preset | buyers | arrival | stock | duration / bucket | teaches |
|---|---|---|---|---|---|---|
| `double11-peak` | `04-conditional-update` | 175,000,000 | spike 600,000 ms (peak 583,333/s) | 1,000,000 | 900,000 / 1,000 ms | One hot row caps an unlimited fleet |
| `double11-2012` | `01-naive-rmw` | 50,000,000 | spike 300,000 ms | 100,000 | 600,000 / 1,000 ms | Lost updates at giant scale |
| `double11-waves` | `03-optimistic-retry` | 30,000,000 | waves {3, 120,000 ms, gap 180,000 ms} | 300,000 | 900,000 / 1,000 ms | Retry storms in waves |

**F14. Cross-validation** (`testdata/xval/flashsale.json`). Seed `000000000000002a`.
- **Tier `100k` (steady):** scenario `xval-100k`: 100,000 buyers, `uniform{200,000 ms}`, stock 50,000, other buyer fields as F13. Tier patch: `/boxes/2/replicas 40`, `/boxes/3/max_connections 400`, `/boxes/3/cpu_cores 8`. Duration 260,000 ms.
- **Tier `1m` (overload):** scenario `xval-1m`: 1,000,000 buyers, `spike{100,000 ms}`, stock 100,000. Tier patch: `/boxes/2/replicas 200`, `/boxes/3/max_connections 2000`, `/boxes/3/cpu_cores 16`. Duration 180,000 ms.
- **Cases:**
  - Tier 100k: `p1`, `p1-rr` (`/boxes/3/isolation: "repeatable_read"`), `p2`, `p3`, `p4`, `p4-idem-off` (`/boxes/2/idempotency: false`, `/boxes/2/per_user_limit_check: "none"`), `p4-late-capture` (`/boxes/4/latency: exponential{100 ms}`, `/boxes/4/timeout_ms: 150`), `p1-restore` (`/boxes/4/latency: exponential{100 ms}`, `/boxes/4/fail_prob: 0.2`, `/boxes/4/timeout_ms: 5000`).
  - Tier 1m: `p1`, `p2`, `p3`, `p4`.
- **Metrics** (one extraction function, applied to both engines' buckets and summary):

| metric | definition | rel | abs |
|---|---|---|---|
| `orders_confirmed` | Σ `orders_confirmed_total{sku="sku-0"}` | 0.05 | 50 |
| `sell_out_s` | end of the first bucket with gauge `stock_true{sku="sku-0"}` ≤ 0.5, in s (the duration if never) | 0.10 | 1.0 |
| `ok` | Σ `requests_total{box="buyers",outcome="ok"}` | 0.05 | 50 |
| `sold_out` | Σ the same with `outcome="sold_out"` | 0.10 | 200 |
| `client_failures` | Σ outcomes `error` + `timeout` on buyers | 0.25 | 500 |
| `latency_p50_ms` | `summary.latency.p50_ns` / 1e6 | 0.25 | 5 |
| `latency_p99_ms` | `summary.latency.p99_ns` / 1e6 | 0.40 | 20 |
| `cpu_busy_mean` | mean over buckets of gauge `cpu_busy{box="pg"}` | 0.15 | 0.1 |
| `payment_captured` | Σ `requests_total{box="pay",outcome="captured"}` | 0.05 | 50 |
| `retries_checkout` | Σ `retries_total{box="checkout"}` | 0.30 | 100 |
| `errors_40001` | Σ `errors_total{box="checkout",code="40001"}` | 0.30 | 100 |
| `check:<id>` | the check's `value` | `CHECK_REL` (F11) | 20 (undersold 10; fairness rel 0, abs 0.05) |

- Every case uses the first nine metrics. The extras:
  - `p1`: `check:oversold`;
  - `p1-rr`: `errors_40001`, `check:oversold`;
  - `p3` (both tiers): `retries_checkout`;
  - `p4` (both tiers): `check:fairness`;
  - `p4-idem-off`: `check:duplicate_orders`, `check:per_user_limit`;
  - `p4-late-capture`: `check:payment_order_match`;
  - `p1-restore`: `check:undersold`, `check:oversold`.
- **Agreement:** `|flow − exact| ≤ max(abs, rel·|exact|)`. For `check:*`, the statuses must also agree: an exact `fail` needs a flow `fail` or `warn`, and an exact `pass` needs a flow `pass` or `warn`.

**F15. Later box families (gated; the reconciler sharpens these against the landed code).** Each family maps onto the F4 station, F2/F3 series and F8 race-window primitives. Every family ships with a directional story test that mirrors its exact preset test, and with one tier-100k xval case per new preset.

| Family (source decision) | Flow mapping |
|---|---|
| MySQL (P2b D4) | Same CPU and row-lock stations as Postgres. Windows follow D4's isolation table: naive RMW under MySQL REPEATABLE READ loses updates (a current read for UPDATE), not 40001. Deadlock detection: lock waiters above 200 abort as deadlocks, a fraction `max(0, backlog − 200) / backlog` per tick |
| Row per unit + SKIP LOCKED (D5) | No hot lock. The lock station becomes `min(remaining units, in-flight txns)` parallel servers with no wait (SKIP LOCKED); `on_empty` follows D5 |
| Bucketed stock (D6) | `buckets` lock stations, each holding stock/buckets and fed evenly. A false sold-out is a decision whose `probes` probed buckets are all empty while Σ stock > 0: probability `(empty share)^probes` per decision |
| Group commit (D7) | Lock station capacity `max_batch / H` per second; extra wait ≤ `max_wait_us` |
| Distributed SQL (D8) | Row-lock station on the leader, with the consensus round trip added to every commit; conflicts are F8 RR windows |
| NoSQL (D9) | A per-item write station capped at the D9 per-item rate; conditional-write conflicts are F8 windows |
| Connection pooler (D10) | An extra pool station between checkout and store; transaction mode holds a server connection per transaction only |
| Read replicas (D11) | A replica read adds the replica lag `ℓ` to the race window: `m = λ_c · (w + ℓ)` |
| Lock strategies (D12) | A lock station on the lock backend. A safety violation estimate is `λ · P(hold > ttl)` (two holders), with no fencing |
| Cache / KV (D13) | A single-threaded station (`c = 1`) for scripts; a hot key on one slot; Memcached `decr` clamps at 0 |
| fakepay and payment flows (D14–D15) | The F9 stage gains branches with probabilities and delay lines for pending, unknown, late authorisation and duplicated webhooks, each feeding the payment↔order estimator |
| Brokers and workers (D16–D18) | Queue backlog = station backlog (the consumer-lag gauge); consumers = `min(partitions, workers)` servers; crash and poison shares become redelivery/loss fractions |
| Outbox relay (D19) | A delay of poll interval / 2 + batch service; CDC lag as a delay line |
| Reservation expiry (D20) | A TTL delay line releases the unpaid share; late payment after expiry feeds a refund estimator |
| P2b faults (D21) | Time-indexed capacity or loss windows applied to the target role's stations |
| Deployment, cluster, autoscaler (P2d K2–K9) | Replica-group servers become time-varying: ready pods × threads. Rolling-update dips and pending pods follow K3/K8 timings. HPA runs its exact K9 rules every 15 s on the fluid utilisation (they are deterministic arithmetic) |
| Probes, CrashLoopBackOff (K10–K11) | A liveness failure share = `P(probe latency > timeout)` per period; restarts remove capacity per the K11 backoff |
| Gateway and mesh (K13–K14) | The hop-retry amplification factor on inflow; a sidecar concurrency limit as a station; outlier ejection removes capacity share |
| Chaos (K12) | Time windows of added latency (delay-line shift) and loss/reset (error fractions) on the target role |
| KEDA (K15) | Worker servers follow the K15 rules on the fluid queue lag |

---

## File Structure

```
clippy.toml                                   # NEW: bans platform float maths (Task 1)
Cargo.toml                                    # + member "engine/flow" (Task 2)
Cargo.lock                                    # + failcraft-engine-flow (written by cargo)
Makefile                                      # + xval target; ci runs it (Task 9)
CONTRIBUTING.md                               # flow determinism note (Task 3); xval + "a new box needs a flow model" (Task 9)
DESIGN.md                                     # "Estimated" labelling rule (Task 14)
schema/src/flashsale/output.rs                # + Uncertainty, Check.uncertainty (Task 1)
schema/src/flashsale/mod.rs, schema/src/lib.rs  # re-export Uncertainty
schema/generated/flashsale-summary.schema.json  # regenerated
packages/schema-ts/src/{generated.ts,index.ts}   # regenerated + re-export
engine/core/src/metrics.rs                    # + Metrics::observe_ns_n (Task 1)
engine/flow/                                  # NEW crate failcraft-engine-flow (Task 2)
  Cargo.toml
  src/lib.rs         # re-exports
  src/dist.rs        # mean_s, scv, quantile_s, cdf_s, norm_cdf, norm_inv, PROBES, probe_u
  src/station.rs     # Station, Service, Wait, StationStep, RHO_MAX
  src/series.rs      # DelayLine<W>, Carry, split_count, Fifo<N>
  src/estimate.rs    # Estimate, count_estimate, share_estimate, count_status, Z90
engine/registry/src/lib.rs                    # engine dispatch; real mode needs exact (Task 3)
sims/flashsale/model/
  Cargo.toml                                  # + failcraft-engine-flow
  src/lib.rs                                  # pub mod flow; build_flow; parse_and_validate per engine
  src/validate.rs                             # validate(p, engine)
  src/metrics.rs                              # Handles::register(&mut Metrics, …)
  src/postgres.rs                             # program/Step/locks_row become pub(crate)
  src/model.rs                                # Handles::register call site
  src/flow/mod.rs        # FlashSaleFlow, FlowEvent, dt_ms, tick loop, digest (Task 3)
  src/flow/client.rs     # arrivals, classes, tries, timeouts, replays, buyer metrics (Task 4)
  src/flow/server.rs     # routing, threads, pool, gate, CPU, row lock, decisions (Tasks 5–7)
  src/flow/race.rs       # race windows: lost updates, 40001, optimistic conflicts (Task 6)
  src/flow/payment.rs    # payment, confirm/restore, idempotency, duplicates (Task 7)
  src/flow/estimates.rs  # FlowFacts → FlashSaleSummary, CHECK_REL, FAIRNESS_ABS (Task 8)
  src/flow/{sql,kv,queue,fakepay}.rs  # P2b families (Task 8b, gated)
  src/flow/k8s.rs        # P2d families (Task 8c, gated)
  tests/common/mod.rs    # + run_flow, FlowRun
  tests/flow.rs          # engine behaviour (Tasks 3–8)
  tests/xval.rs          # cross-validation (Task 9)
  tests/flow_presets.rs  # qualitative presets on the flow engine (Task 10)
  tests/flow_giant.rs    # giant scenarios tell their story (Task 11)
  tests/perf.rs          # + flow perf (Task 11)
  tests/validate.rs      # engine-aware rows (Task 3)
testdata/flashsale/scenarios/{double11-peak,double11-2012,double11-waves,xval-100k,xval-1m}.json
testdata/flashsale/giant.json                 # giant setups (Task 3)
testdata/xval/flashsale.json                  # tiers, cases, tolerances (Task 9)
testdata/goldens/flashsale-flow.json          # presets 1–4 on flow (Task 10)
testdata/goldens/flashsale-giant.json         # the three giant scenarios (Task 11)
sims/flashsale/ui/src/{presets.ts,results.ts,metrics.ts,index.ts}   # Task 12
sims/flashsale/ui/test/{presets,results,metrics}.test.ts            # Task 12
sims/flashsale/ui/test/flow-contract.test.ts  # wasm flow contract (Task 14)
apps/web/lib/workspace/{doc.ts,store.ts,load.ts}                    # Task 13
apps/web/components/workspace/{title-row,runs-tab}.tsx              # Task 13
apps/web/components/workspace/engine-switch.tsx                     # NEW (Task 13)
apps/web/components/workspace/results/{checks-panel,stat-cards,events-panel}.tsx  # Task 13
apps/web/components/workspace/canvas/smart-box-node.tsx             # ≈ on node lines (Task 13)
apps/web/test/{doc,store,load,title-row,results,runs-tab}.test.ts(x)  # Task 13
apps/web/app/scenarios/page.tsx               # "Giant scale" section (Task 14)
apps/web/content/docs/{flow-engine.mdx,meta.json}  # Task 14
apps/web/components/docs/xval-table.tsx       # tolerance table from testdata/xval (Task 14)
apps/web/app/docs/[[...slug]]/page.tsx        # + XvalTable in the MDX components (Task 14)
apps/web/e2e/{workspace,scenarios,docs,a11y}.spec.ts  # Task 14
```

---

### Task 1: Uncertainty in checks, weighted histogram records, float-maths guard

**Files:**
- Modify: `schema/src/flashsale/output.rs`, `schema/src/flashsale/mod.rs`, `schema/src/lib.rs`, `sims/flashsale/model/src/checks.rs` (the `verdict` constructor: `uncertainty: None`), any other `Check { … }` literal (`rtk grep -n "Check {" sims schema`)
- Modify: `engine/core/src/metrics.rs`
- Create: `clippy.toml`
- Regenerate: `schema/generated/flashsale-summary.schema.json`, `packages/schema-ts/src/generated.ts`; modify `packages/schema-ts/src/index.ts` (re-export `Uncertainty`)

**Interfaces:**
- Produces:
  - `#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)] pub struct Uncertainty { pub lo: f64, pub hi: f64 }`, doc: "90% interval of an estimated check value (flow engine)."
  - `Check` gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub uncertainty: Option<Uncertainty>`. Exact and real output is unchanged on the wire.
  - `Metrics::observe_ns_n(&mut self, h: HistId, v: u64, n: u64)`: records `n` samples of `v` (`record_n`, falling back to `saturating_record_n`); `n = 0` is a no-op.
  - TS: `Uncertainty` and `Check.uncertainty?: Uncertainty | null` from `@failcraft/schema-ts`.

- [ ] **Step 1: Write the failing tests.**
  - `schema/src/flashsale/mod.rs`: `check_uncertainty_is_optional`:

```rust
let c: Check = serde_json::from_value(json!({"id":"oversold","status":"pass","value":0.0,"witnesses":[]})).unwrap();
assert_eq!(c.uncertainty, None);
assert!(!serde_json::to_string(&c).unwrap().contains("uncertainty"));
let e = Check { estimate: true, uncertainty: Some(Uncertainty { lo: 1.5, hi: 9.0 }), ..c };
assert_eq!(serde_json::to_value(&e).unwrap()["uncertainty"], json!({"lo":1.5,"hi":9.0}));
```

  - `engine/core/src/metrics.rs`: `observe_ns_n_records_weighted_counts`: register a histogram; `observe_ns_n(h, 1_000, 3)`, `observe_ns_n(h, 9_000, 1)`, `observe_ns_n(h, 5, 0)`; close a bucket. Assert `count == 4`, `p50_ns == 1_000` (within hdr precision: `(999..=1_001).contains`), `max_ns` within 0.1% of 9,000.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-schema check_uncertainty && cargo test --locked -p failcraft-engine-core observe_ns_n`. Expected: FAIL to compile (`no field uncertainty`, `no method observe_ns_n`).
- [ ] **Step 3: Implement** the type, the field (add `uncertainty: None` to every existing literal), `observe_ns_n`, and the re-exports. Create `clippy.toml` with `disallowed-methods` for `f64::{exp, exp2, exp_m1, ln, ln_1p, log, log2, log10, powf, powi, sin, cos, tan, asin, acos, atan, atan2, sinh, cosh, tanh, cbrt, hypot, mul_add}` and `f32::{exp, ln, powf, powi, sin, cos, mul_add}`, each with `reason = "platform maths breaks cross-target determinism; use libm"`. Run `PATH=/opt/homebrew/bin:$PATH make schema` to regenerate.
- [ ] **Step 4: Verify.**
  - `cargo test --locked -p failcraft-schema -p failcraft-engine-core -p failcraft-sim-flashsale -p failcraft-registry`. Expected: PASS. `golden_cases_match` passes unchanged (exact output untouched).
  - `cargo clippy --locked --workspace --all-targets -- -D warnings`. Expected: no warnings (no current code uses a banned method).
  - `PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: `failcraft-engine-flow` primitives

**Files:**
- Create: `engine/flow/Cargo.toml` (`name = "failcraft-engine-flow"`, workspace edition/licence/version; deps `failcraft-schema = { path = "../../schema" }`, `libm = "0.2"`), `engine/flow/src/{lib.rs,dist.rs,station.rs,series.rs,estimate.rs}`
- Modify: `Cargo.toml` (append `"engine/flow"` to `members`)
- Test: inline `#[cfg(test)]` modules in each source file

**Interfaces:**
- Consumes: `failcraft_schema::{Dist, CheckStatus}`.
- Produces (F3, F4, F2, F11):
  - `dist.rs`: `pub const PROBES: usize = 32`; `pub fn probe_u(stage: usize, j: usize) -> f64`; `pub fn mean_s(d: &Dist) -> f64`; `pub fn scv(d: &Dist) -> f64`; `pub fn quantile_s(d: &Dist, u: f64) -> f64`; `pub fn cdf_s(d: &Dist, t_s: f64) -> f64`; `pub fn norm_cdf(x: f64) -> f64`; `pub fn norm_inv(p: f64) -> f64`.
  - `station.rs`: `pub const RHO_MAX: f64 = 0.98`; `#[derive(Clone, Copy, Debug)] pub struct Service { pub mean_s: f64, pub scv: f64 }`; `#[derive(Clone, Copy, Debug, Default)] pub struct Wait { pub fluid_s: f64, pub p_wait: f64, pub cond_mean_s: f64 }` with `mean_s(&self) -> f64`, `survival(&self, t_s: f64) -> f64`, `quantile_s(&self, u: f64) -> f64`; `pub struct StationStep { pub served: f64, pub reneged: f64, pub rho: f64, pub busy: f64, pub wait: Wait }`; `pub struct Station { pub servers: f64, pub backlog: f64 }` with `new(servers: f64) -> Station` and `step(&mut self, inflow: f64, svc: Service, dt_s: f64, patience_s: Option<f64>) -> StationStep`.
  - `series.rs`:
    - `pub struct DelayLine<const W: usize>`: a ring of `[f64; W]` slots, with `new(horizon_ticks: usize)`, `add(&mut self, now: usize, at: usize, mass: [f64; W])` (an `at` beyond the horizon lands in the last slot and `debug_assert!`s), `take(&mut self, now: usize) -> [f64; W]`, `spread(&mut self, now: usize, mass: [f64; W], delays_s: &[f64; PROBES], dt_s: f64)` (1/J of the mass per probe, at `now + ⌈delay/dt⌉`, with a minimum of 1 tick).
    - `#[derive(Default)] pub struct Carry { total: f64, emitted: u64 }` with `add(&mut self, mass: f64) -> u64` and `total(&self) -> f64`.
    - `pub fn split_count(n: u64, j: usize) -> u64`.
    - `pub struct Fifo<const N: usize>` over `Chunk<N> { pub tick: u32, pub mass: [f64; N] }`, with:
      - `push(&mut self, tick: u32, mass: [f64; N])`, which merges into the back chunk when the tick is equal;
      - `total(&self) -> f64`;
      - `pop_into(&mut self, amount: f64, out: &mut Vec<Chunk<N>>)`, which pops from the front and splits the last chunk proportionally;
      - `age_out(&mut self, cutoff: u32, f: impl FnMut(&mut Chunk<N>))`, which calls `f` once per chunk, the first time `tick ≤ cutoff`, through a monotone cursor.
  - `estimate.rs`: `pub const Z90: f64 = 1.6448536269514722`; `#[derive(Clone, Copy, Debug, PartialEq)] pub struct Estimate { pub mean: f64, pub lo: f64, pub hi: f64 }`; `pub fn count_estimate(mean: f64, rel: f64) -> Estimate`; `pub fn share_estimate(p: f64, n: f64, abs: f64) -> Estimate`; `pub fn count_status(e: &Estimate) -> CheckStatus`.

- [ ] **Step 1: Write the failing tests** (names and assertions):
  - `dist.rs`:
    - `exponential_quantile_and_mean`: `mean_s(exp 1 ms) == 0.001`; `quantile_s(exp 1 ms, 0.5)` within 1e−15 of `0.001·ln 2`; `cdf_s(exp 1 ms, 0.001)` within 1e−15 of `1 − e^−1`.
    - `lognormal_median_and_scv`: median 2 ms, σ 0.5: `quantile_s(…, 0.5)` within 1e−12 of 0.002; `scv` within 1e−12 of `e^0.25 − 1`; `cdf_s(…, 0.002)` within 1e−12 of 0.5.
    - `norm_inv_matches_known_points`: `norm_inv(0.975)` within 1e−12 of 1.959963984540054; `norm_inv(0.5) == 0.0`; `norm_cdf(norm_inv(p))` within 1e−12 of p for p ∈ {1e−9, 0.01, 0.3, 0.9, 1 − 1e−9}.
    - `uniform_and_constant`: `scv(uniform 0..2 ms)` within 1e−12 of 1/3; `quantile_s(constant 5 ns, 0.9) == 5e−9`.
    - `probes_are_a_permutation`: for each stage 0..8, the sorted `probe_u(s, j)` over j equal `(j + 0.5)/32`.
  - `station.rs`:
    - `mm1_mean_wait_matches_theory`: c 1, S 1 ms, scv 1, inflow 0.8 per tick of 1 ms (ρ 0.8): `wait.mean_s()` within 1e−12 of 0.004 (= ρS/(1−ρ)).
    - `mmc_close_to_erlang_c`: c 8, S 10 ms, scv 1, ρ 0.9: `wait.mean_s()` within 10% of the Erlang C mean wait 0.007129 s (precomputed from the recursion B(k) = aB(k−1)/(k + aB(k−1)), C = B/(1 − ρ(1 − B)), W = C·S/(c(1 − ρ))).
    - `overload_backlog_grows_linearly`: c 1, S 1 ms, inflow 2 per 1 ms tick for 100 ticks: `backlog == 100.0` exactly; final `wait.fluid_s == 0.1`; `p_wait == 0`.
    - `patience_caps_the_backlog`: same overload with patience 0.01 s: backlog never above `10.0 + 1e−9`; Σ reneged == 200 − Σ served − final backlog.
    - `idle_station_has_no_wait`: inflow 0 gives `rho == 0`, `wait.mean_s() == 0`, and no NaN.
    - `wait_quantile_inverts_survival`: for a stationary wait (p_wait 0.3, cond 0.01 s, fluid 0.002 s), `survival(quantile_s(u))` within 1e−12 of `1 − u` for u ∈ {0.75, 0.9, 0.99}, and `quantile_s(0.5) == 0.002`.
  - `series.rs`:
    - `carry_emits_rounded_cumulative`: adds 0.4, 0.4, 0.4 → emits 0, 0, 1; `total` 1.2.
    - `split_count_sums_exactly`: for n ∈ {0, 1, 31, 32, 33, 1_000_003}, Σ_j split_count(n, j) == n.
    - `delay_line_spreads_over_probes`: `spread` mass [32.0] with all 32 delays 0.005 s at dt 0.001 → `take(5)` returns [32.0] and every other tick [0.0].
    - `fifo_pops_proportionally`: push (1, [2, 2]), (2, [6, 0]); `pop_into(5)` returns chunk 1 whole and [3, 0] of chunk 2; `total() == 3`.
    - `fifo_age_out_visits_each_chunk_once`: chunks at ticks 1, 2, 3; `age_out(2)` visits 1 and 2; then `age_out(3)` visits only 3.
  - `estimate.rs`:
    - `count_interval`: `count_estimate(100, 0.3)` gives mean 100, lo within 1e−9 of 53.551463730485, hi within 1e−9 of 146.448536269515; `count_estimate(0, 0.3) == {0, 0, 0}`.
    - `count_status_rule`: lo 1 → `Fail`; lo 0 and hi 1 → `Warn`; hi 0.99 → `Pass`.
    - `share_interval_clips`: `share_estimate(0.99, 10, 0.05).hi == 1.0`; `share_estimate(1.0, 0.0, 0.05) == {1, 1, 1}` (no winners).
- [ ] **Step 2: Run** `cargo test -p failcraft-engine-flow` (not `--locked`: this first run writes the `Cargo.lock` entry). Expected: FAIL to compile (missing items).
- [ ] **Step 3: Implement** per F2–F4 and F11. `norm_inv` uses Acklam's coefficients plus one Halley step (`e = norm_cdf(x) − p; u = e·√(2π)·e^(x²/2); x −= u/(1 + x·u/2)`), with `libm::exp`/`libm::log`/`libm::sqrt` throughout. Return 0 (not NaN) whenever a denominator is 0.
- [ ] **Step 4: Verify.** `cargo test --locked -p failcraft-engine-flow && cargo clippy --locked -p failcraft-engine-flow --all-targets -- -D warnings`. Expected: PASS, no warnings. `git diff --stat Cargo.lock` shows only the new package and its edges.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Engine-aware validation, flow skeleton, registry dispatch, giant data

**Files:**
- Modify:
  - `sims/flashsale/model/src/validate.rs` (signature `validate(p, engine)`; exact-only caps)
  - `sims/flashsale/model/src/lib.rs` (`parse_and_validate` per engine; `pub mod flow;`; `build_flow`)
  - `sims/flashsale/model/src/metrics.rs` (`Handles::register(m: &mut Metrics, topo, sku_ids)`), `src/model.rs` (its call site), `src/real.rs` and other `validate` callers (pass `EngineKind::Exact`)
  - `sims/flashsale/model/Cargo.toml` (+ `failcraft-engine-flow = { path = "../../../engine/flow" }`)
  - `engine/registry/src/lib.rs`
  - `sims/flashsale/model/tests/validate.rs` (the `"engine flow"` reject row is removed: flow is now valid), `tests/common/mod.rs` (+ `run_flow`)
  - `CONTRIBUTING.md` ("Determinism rules": the time bullet gains "The flow engine's rate maths may use `f64` seconds inside a tick; the clock stays integer ns.")
- Create: `sims/flashsale/model/src/flow/mod.rs`, `sims/flashsale/model/tests/flow.rs`, `testdata/flashsale/scenarios/{double11-peak,double11-2012,double11-waves}.json`, `testdata/flashsale/giant.json`

**Interfaces:**
- Consumes: Task 2 crate; `EngineKind` from schema.
- Produces:
  - `pub fn validate(p: &FlashSaleParams, engine: EngineKind) -> Result<Topology, String>`. For `Exact`: `scenario: buyers.count must be ≤ 5000000 for the exact engine; use the flow engine for larger runs`, and the unchanged attempts-total rule. For `Flow`, neither rule applies.
  - `parse_and_validate(req)` validates for `req.engine`. For flow it also checks `req.duration_ms ≤ MAX_FLOW_DURATION_MS` (error text per F1). It no longer rejects flow.
  - `pub fn build_flow(req: &RunRequest, opts: EngineOptions, engine_version: &str) -> Result<Engine<flow::FlashSaleFlow>, String>`. It errors with `engine must be "flow" for build_flow` on an exact request (an internal misuse guard).
  - `pub mod flow` exports:
    - `FlashSaleFlow`, `FlowEvent`;
    - `pub const MAX_FLOW_TICKS: u64 = 200_000`, `pub const MAX_FLOW_DURATION_MS: u64 = 20_000_000`, `pub const DT_LADDER_MS: [u64; 7]`;
    - `pub fn dt_ms(duration_ms: u64) -> u64`.
  - `FlashSaleFlow::new(topo: Topology, p: FlashSaleParams, duration_ms: u64) -> FlashSaleFlow`. In this task the tick sets only the SKU gauges (R = T = initial). `sim_summary` returns a valid `FlashSaleSummary` with empty `checks` until Task 8.
  - A private `fn kind_flow_arm(id: &Ident, c: &BoxConfig) -> Result<(), String>` in `flow/mod.rs`: an exhaustive `match` (no `_`) that is the single place listing the kinds the flow models. Every P2a kind returns `Ok`. A kind that exists in the landed schema but has no flow model yet (P2b/P2d kinds, until Tasks 8b/8c) returns `Err("<id>: no flow model for kind <kind> yet")`. `build_flow` calls it for every box after validation.
  - Registry: the flashsale row dispatches `EngineKind::Exact → build`, `EngineKind::Flow → build_flow`. `buyer_schedule` returns `Err("real mode needs engine \"exact\"")` for a flow request, before validation.
  - `tests/common`: `pub struct FlowRun { pub engine: Engine<FlashSaleFlow>, pub summary: RunSummary, pub counters: BTreeMap<String, u64>, pub buckets: Vec<BucketSnapshot> }` and `pub fn run_flow(req: &RunRequest) -> FlowRun` (same loop as `run`). Also `pub fn flow_request(design, scenario, duration_ms) -> RunRequest` (`request` with `engine: Flow` and seed `000000000000002a`).
  - `testdata/flashsale/giant.json`: `{"cases":[{"id","title","teaches","preset","scenario","duration_ms","bucket_ms","design_patch":{<json pointer>: value}}]}` with the three F13 rows. The scenario files hold the F13 scenario values.

- [ ] **Step 1: Write the failing tests.**
  - `tests/validate.rs`:
    - `exact_rejects_giant_with_flow_hint`: the `double11-peak` scenario with preset 04 on exact → the error contains `"use the flow engine"`; the same on flow → `Ok`.
    - `flow_duration_cap_boundary`: flow at 20,000,000 ms → `Ok`; at 20,000,001 → error `"duration_ms must be ≤ 20000000 for the flow engine"`.
    - `buyer_cap_boundary` stays as is (exact).
  - `tests/flow.rs`:
    - `dt_ladder`: `dt_ms(60_000) == 1`, `dt_ms(200_000) == 1`, `dt_ms(200_001) == 2`, `dt_ms(900_000) == 5`, `dt_ms(20_000_000) == 100`.
    - `flow_ticks_are_events`: preset 04 + `alibaba-2012-mini`, 60,000 ms → `summary.events_processed == 60_000`, not truncated, `end_time_ns == 60_000_000_000`.
    - `flow_same_request_same_hashes`: two runs → equal `result_hash` and `output_hash`.
    - `flow_buckets_ignore_the_seed`: seeds `…2a` and `…2b` → identical `buckets` vectors and `sim_summary`.
    - `every_p2a_box_kind_builds_on_flow`: preset 04 (it has all five kinds) builds with `build_flow`.
  - `engine/registry/src/lib.rs` tests:
    - `flashsale_runs_on_both_engines`: the flashsale golden request with `engine` set to `"flow"` and `duration_ms` 1000 finishes with `Done`.
    - `flow_engine_is_flashsale_only`: the toy golden request with `"flow"` → `"engine must be \"exact\" for this sim"`.
    - `real_mode_needs_exact`: `buyer_schedule` of a flow flashsale request → `"real mode needs engine \"exact\""`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow --test validate && cargo test --locked -p failcraft-registry`. Expected: FAIL to compile (`build_flow`, `dt_ms`, `flow` missing; `validate` arity).
- [ ] **Step 3: Implement** per F1. The `Tick` handler order is: compute the tick, record metrics, compute the digest, schedule the next tick. Pass `EngineKind::Exact` at every existing exact `validate` call site.
- [ ] **Step 4: Verify.**
  - `cargo test --locked -p failcraft-sim-flashsale -p failcraft-registry && cargo clippy --locked -p failcraft-sim-flashsale -p failcraft-registry -p failcraft-engine-flow --all-targets -- -D warnings -A dead_code`. Expected: PASS. `golden_cases_match` is unchanged. (`-A dead_code` until Task 8; ruling P2a-16 pattern.)
  - `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/flashsale/giant.json testdata/flashsale/scenarios`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Client flows (buyers box)

**Files:**
- Create: `sims/flashsale/model/src/flow/client.rs` (with inline tests)
- Modify: `sims/flashsale/model/src/flow/mod.rs` (owns a `Client`; the tick calls `sends` and feeds the sends to a provisional server stub that answers every full try `sold_out` at once. Task 5 replaces the stub.)
- Test: inline `#[cfg(test)]` in `client.rs`; `tests/flow.rs`

**Interfaces:**
- Consumes: Task 2 (`DelayLine`, `Carry`, `probe_u`, `quantile_s`); `Handles` and the `metrics.rs` index constants; `entities::Outcome`.
- Produces (F5):
  - `pub(crate) const MAX_TRIES: usize = 10` (the P2a-29 cap).
  - `pub(crate) struct Sends { pub full: [f64; MAX_TRIES], pub replay: [f64; MAX_TRIES], pub double_click: f64, pub early: f64 }`. `early` is the mass-weighted early share, in [0, 1].
  - `pub(crate) struct Client`, with:
    - `new(s: &Scenario, dt_s: f64, horizon_ticks: usize, total_ticks: usize) -> Client`;
    - `sends(&mut self, k: usize) -> Sends`;
    - `respond(&mut self, k: usize, try_ix: usize, mass: f64, early: f64, o: Outcome, latency_s: f64, m: &mut Metrics, h: &Handles)`. An `Error` schedules try `try_ix + 1` (full) when `try_ix + 1 < max_attempts`, and counts `retries_total{box=buyers}`;
    - `timeout(&mut self, k: usize, try_ix: usize, mass: f64, early: f64, replay: bool, m: &mut Metrics, h: &Handles)`, which records latency = `timeout_ms` and schedules the next try as a replay or a full try;
    - `timeout_ticks(&self) -> u32`;
    - `winners(&self) -> (f64, f64)`: the total and early `ok` mass;
    - `replay_mix(&self) -> [f64; 5]`: this tick's outcome shares of completed first tries, errors excluded, summing to 1 (all `sold_out` before any completion).

- [ ] **Step 1: Write the failing tests** (inline in `client.rs`, dt 1 ms):
  - `spike_sends_follow_the_arrival_law`: N 1,000,000, spike 2,000 ms, think 0, run 2,000 ticks: Σ first sends within 1e−6 relative of N, and the mass in the first 1,000 ticks within 1e−9 relative of 750,000.
  - `waves_split_buyers_by_index`: N 10, waves {3, 100 ms, 100 ms}: the mass in wave 0's window = 4 (indices 0, 3, 6, 9) within 1e−9.
  - `constant_think_time_shifts_sends`: uniform 1,000 ms, think constant 500 ms: no mass before tick 500, and Σ sends = N.
  - `double_clicks_follow_their_delay`: double_click_prob 0.5, delay constant 100 ms: double-click mass at tick k+100 = 0.5 × first-send mass at tick k (within 1e−12).
  - `errors_retry_until_max_attempts`: retry {3, fixed 100 ms}: `respond(0, 0, 1.0, …, Error, …)` puts full try 1 mass 1.0 at tick 100; `respond(100, 1, …, Error)` puts try 2 at tick 200; `respond(200, 2, …, Error)` schedules nothing; buyer retries counter total == 2.
  - `timeout_retry_is_a_replay_when_asked`: `timeout(…, replay: true)` puts the mass in `replay[1]`; `replay: false` puts it in `full[1]`.
  - `early_cut_matches_stock`: N 1,000, stock₀ 250, uniform 1,000 ms: `early` == 1.0 for every tick before 250 and 0.0 for every tick from 251 on.
  - `tests/flow.rs` `flow_client_resolves_every_try`: `tiny(conditional_update, read_committed)` with the stub, `scenario(10_000, 0, 1_000)` (stock 0, so everything is sold out), 5 s: Σ buyer outcomes == 10,000 exactly (the helper has no double clicks and one try).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale flow::client && cargo test --locked -p failcraft-sim-flashsale --test flow`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** `Client` per F5, with the horizon = `timeout_ms + max backoff bound + max double-click probe delay + 1 s`, in ticks.
- [ ] **Step 4: Verify.** The Step 2 commands plus clippy (`-A dead_code`). Expected: PASS. `cargo test --locked -p failcraft-registry --test golden` is unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Server core: routing, threads, pool, gate, CPU, row lock, correct strategies

**Files:**
- Create: `sims/flashsale/model/src/flow/server.rs`
- Modify: `sims/flashsale/model/src/postgres.rs` (`Step`, `program`, `Step::locks_row` become `pub(crate)`; nothing else), `src/flow/mod.rs` (drop the stub; wire `Server`)
- Test: `sims/flashsale/model/tests/flow.rs`

**Interfaces:**
- Consumes: Task 4 `Client`/`Sends`; Task 2 `Station`, `Fifo`, `DelayLine`, `Carry`; `program`, `TxnKind`, `Topology`, `Handles`.
- Produces (F6, F7):
  - `#[derive(Clone, Debug, Default)] pub struct FlowFacts { pub initial: u64, pub per_user_limit: Option<u32>, pub created: f64, pub confirmed: f64, pub restored: f64, pub row: f64, pub truth: f64, pub false_sold_out: f64, pub duplicates: f64, pub over_limit: f64, pub late_captures: f64 }`, re-exported from `flow`. `FlashSaleFlow::facts(&self) -> &FlowFacts` is public, so integration tests can assert on facts before Task 8 builds the checks.
  - `pub(crate) struct Server`, with:
    - `new(topo: &Topology, s: &Scenario, dt_s: f64, horizon_ticks: usize) -> Server`;
    - `step(&mut self, k: usize, sends: Sends, client: &mut Client, m: &mut Metrics, h: &Handles)`;
    - `facts(&self) -> &FlowFacts`;
    - `state_bits(&self, out: &mut Vec<u64>)` (the F1 digest input).
  - `pub(crate) fn hold(program: &[Step], c: &PgCost) -> (f64 /*mean_s*/, f64 /*scv*/)`, where `PgCost { stmt: Service, commit: Service, app: Service, cpu_wait_s: f64 }` (the F7 walk from the first `locks_row` step through `Commit`).
  - Payment in this task: a success on a checkout with a payment link is treated as captured and confirmed at once (marked `// replaced in Task 7`). Task 7 removes it.

- [ ] **Step 1: Write the failing tests** (`tests/flow.rs`; `tiny()` designs unless named):
  - `hold_walks_the_program` (unit, in `server.rs`): with `stmt` 0.3 ms, `commit` 1 ms, `app` 2 ms, no CPU wait: `select_for_update` purchase hold == 0.0039 s (ReadForUpdate + App + Update + Insert + Commit); `conditional_update` == 0.0016 s; `naive_rmw` == 0.0016 s; a sold-out `conditional_update` decision == 0.0013 s (each within 1e−12).
  - `flow_lock_rate_matches_one_over_hold`: `tiny(select_for_update, read_committed)` with (via `set`) `/boxes/1/threads_per_replica` 64, `/boxes/1/pool_size` 64, `/boxes/1/db_timeout_ms` 60000; buyers `scenario(20_000, 1_000_000, 10_000)` with `/buyers/timeout_ms` 60000; 10 s. Σ `orders_confirmed_total` over buckets 20–99 (2 s → 10 s) within ±3% of `8 s / 0.0039 s` = 2,051.3.
  - `flow_conditional_update_never_oversells`: `tiny(conditional_update, read_committed)`, `scenario(10_000, 100, 1_000)`, 10 s: Σ `orders_confirmed_total` ≤ 100, every bucket's `stock_true{sku="sku-0"} ≥ 0`, and Σ `requests_total{box="buyers",outcome="sold_out"}` ≥ 9,800.
  - `flow_db_timeout_reneges_and_retries`: `tiny(select_for_update, …)` with `db_timeout_ms` 50, checkout retry {3, fixed 10 ms}, `scenario(20_000, 1_000_000, 2_000)`, 5 s: `errors_total{box="checkout",code="timeout"}` > 0 and `retries_total{box="checkout"}` > 0.
  - `flow_too_many_clients_surfaces`: replicas 4, pool 50, `max_connections` 20, `scenario(20_000, 1_000_000, 2_000)`, 5 s: `errors_total{box="checkout",code="too_many_clients"}` > 0, and the run finishes with `events_processed == 5_000`.
  - `flow_cpu_busy_bounded_by_cores`: for every bucket of `flow_lock_rate_matches_one_over_hold`, `cpu_busy{box="pg"} ≤ 4 + 1e−9`.
  - `flow_overload_edge_is_stable` (Review Focus 5): `tiny(conditional_update)` with threads 64 and pool 64, where offered = 1.05 × lock capacity (`scenario(6_563, 1_000_000, 10_000)`; capacity 1/1.6 ms = 625/s), 10 s. Every bucket's `queue_depth{box="checkout"} ≥ 0`. The per-bucket confirmed counts over buckets 30–99 have a max/min ratio ≤ 1.25 (no sawtooth). Cumulative confirmed is non-decreasing.
  - `flow_lb_shares_round_robin`: an inline design: buyers → `lb` (round_robin) → checkouts `a` (replicas 1) and `b` (replicas 3), both → `pg` (the `tiny()` settings otherwise). Σ `requests_total{box="lb",outcome="forwarded"}` equals the buyer sends (within 1), and Σ of `b`'s `requests_total` outcomes is 3× `a`'s within 1%.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow && cargo test --locked -p failcraft-sim-flashsale hold_walks`. Expected: FAIL.
- [ ] **Step 3: Implement** `Server` per F6–F7. Run the stations in topological order inside the tick; use last tick's `h̄`, `W_cpu` and `W_lock` (one-tick lag). Damp the lag as `h̄ ← 0.5·h̄_prev + 0.5·h̄_new` only if `flow_overload_edge_is_stable` needs it, and say so in the report.
- [ ] **Step 4: Verify.** `cargo test --locked -p failcraft-sim-flashsale -p failcraft-registry` plus clippy (`-A dead_code`). Expected: PASS. Exact goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Race windows: lost updates, 40001, optimistic conflicts

**Files:**
- Create: `sims/flashsale/model/src/flow/race.rs`
- Modify: `sims/flashsale/model/src/flow/server.rs` (lock-outflow decisions call `race`)
- Test: inline `#[cfg(test)]` in `race.rs`; `tests/flow.rs`

**Interfaces:**
- Consumes: Task 5 `Server` internals (lock outflow, `λ_c`, waits).
- Produces (F8):
  - `pub(crate) fn window_s(strategy: &StockStrategy, iso: Isolation, app_mean_s: f64, cpu_wait_s: f64, lock_wait_s: f64, pre_snapshot_s: f64) -> f64`;
  - `pub(crate) fn stale(m: f64) -> f64` (`1 − e^(−m)` via `libm::exp`);
  - `pub(crate) fn row_rate(net_rate: f64, commit_rate: f64, window_s: f64) -> f64` (`net / (1 + commit_rate·window)`).

- [ ] **Step 1: Write the failing tests.**
  - Inline:
    - `row_rate_formula`: `row_rate(-100.0, 100.0, 0.01) == -50.0`; `row_rate(-100.0, 100.0, 0.0) == -100.0`.
    - `stale_formula`: `stale(0.0) == 0.0`; `stale(1.0)` within 1e−15 of `1 − e^−1`.
    - `windows_by_strategy`: `window_s(conditional_update, read_committed, …) == 0.0`; `window_s(select_for_update, read_committed, …) == 0.0`; `window_s(naive_rmw, read_committed, 0.002, 0.0001, 0.003, 0) == 0.0051`; `window_s(conditional_update, repeatable_read, 0.002, 0.0, 0.003, 0.0) == 0.003` (snapshot at the UPDATE: the lock wait only).
  - `tests/flow.rs` (preset + `alibaba-2012-mini`, 60 s, flow):
    - `flow_naive_rc_oversells`: preset 01 → Σ `orders_confirmed_total` > 500, and the last bucket's `stock_true{sku="sku-0"} < 0`.
    - `flow_naive_rr_aborts_instead`: preset 01 with `/boxes/3/isolation = "repeatable_read"` → Σ confirmed ≤ 500 and Σ `errors_total{box="checkout",code="40001"}` > 0.
    - `flow_optimistic_retries_and_stays_correct`: preset 03 → Σ confirmed ≤ 500 and `retries_total{box="checkout"}` > 0.
    - `flow_correct_strategies_keep_row_equal_truth`: presets 02 and 04 → in every bucket, `stock_remaining == stock_true` (within 1e−9).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale flow::race && cargo test --locked -p failcraft-sim-flashsale --test flow`. Expected: FAIL.
- [ ] **Step 3: Implement** per F8.
- [ ] **Step 4: Verify.** As Task 5 Step 4.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Payment, compensations, idempotency, per-user limit, duplicates

**Files:**
- Create: `sims/flashsale/model/src/flow/payment.rs`
- Modify: `sims/flashsale/model/src/flow/server.rs` (remove the Task 5 instant-capture path; route successes through `payment.rs`; resend handling per F10)
- Test: `tests/flow.rs`

**Interfaces:**
- Consumes: Tasks 5–6; `with_pay` and `double_click_run`-style designs from `tests/common`.
- Produces (F9, F10): `pub(crate) struct PaymentStage` with `new(cfg: &PaymentConfig, payment_window_ms: u32, dt_s: f64, horizon_ticks: usize)`, `start(&mut self, k: usize, mass: f64, early: f64)`, and `due(&mut self, k: usize) -> PaymentDue { captured, failed, timed_out, late_captured, early_captured }` (masses this tick). Plus `pub(crate) fn overlap(delays_s: &[f64; PROBES], txn_s: f64) -> f64` (the share of probes with delay < `txn_s`).

- [ ] **Step 1: Write the failing tests** (`tests/flow.rs`):
  - `flow_payment_failures_restore_stock`: `with_pay(tiny(conditional_update, read_committed), 10_000_000, 0.2, 2_000)`, `scenario(5_000, 1_000_000, 5_000)`, 20 s: `failed / (failed + captured)` within 0.2 ± 0.005 (payment counters), and `initial − final stock_true == Σ orders_confirmed_total` within 1.
  - `flow_late_captures_counted`: `with_pay(…, 100_000_000, 0.0, 50)` (answers at 100 ms, gives up at 50 ms): Σ `requests_total{box="pay",outcome="timeout"}` > 0, Σ `requests_total{box="pay",outcome="captured"}` > 0 (late captures count as captures, as in the exact engine), `facts().late_captures > 0`, and Σ `orders_confirmed_total` == 0.
  - `flow_naive_restore_can_undersell`: preset 01, scenario `undersell-demo`, the conformance case's patch (`/boxes/4/latency` exponential 100 ms, `/boxes/4/fail_prob` 0.2, `/boxes/4/timeout_ms` 5000), 60 s: `facts().false_sold_out > 0`.
  - `flow_idempotency_on_has_no_duplicates` / `flow_idempotency_off_duplicates`: `tiny(conditional_update, read_committed)` with `/boxes/1/idempotency` true or false; scenario `scenario(5_000, 1_000_000, 5_000)` with `/buyers/double_click_prob` 0.5 and `/buyers/double_click_delay` constant 1 ms → `facts().duplicates == 0.0` exactly when on, and `> 0` when off.
  - `flow_unique_constraint_blocks_duplicates`: idempotency off, `/boxes/1/per_user_limit_check` `"unique_constraint"`, `/skus/0/per_user_limit` 1 → `facts().duplicates == 0.0` and Σ buyers `limit_exceeded` > 0.
  - `flow_naive_limit_check_needs_overlap`: idempotency off, `naive` check, `/skus/0/per_user_limit` 1, double click p 1.0. A double-click delay of constant 1 ms gives `facts().over_limit > 1`; a constant 5 s delay gives `facts().over_limit < 1`.
  - `flow_payment_latency_shows_in_client_latency`: preset 04 + `alibaba-2012-mini`: `summary.latency.p50_ns ≥ 120_000_000` (the payment median).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow`. Expected: FAIL.
- [ ] **Step 3: Implement** per F9–F10.
- [ ] **Step 4: Verify.** As Task 5 Step 4.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Estimated checks and the flow summary

**Files:**
- Create: `sims/flashsale/model/src/flow/estimates.rs`
- Modify: `sims/flashsale/model/src/flow/mod.rs` (`sim_summary` builds from facts; run-level latency histogram; the client's `winners`)
- Test: `tests/flow.rs`; inline tests in `estimates.rs`

**Interfaces:**
- Consumes: `FlowFacts`, `Client::winners`, Task 2 `count_estimate` / `share_estimate` / `count_status`, schema `Uncertainty`.
- Produces (F11): `pub const CHECK_REL: [(CheckId, f64); 5]` (in `CheckId` order without fairness), `pub const FAIRNESS_ABS: f64 = 0.05` (both re-exported from `flow`); `pub(crate) fn summary(f: &FlowFacts, winners: (f64, f64), latency: &Histogram<u64>, sku: &Ident) -> FlashSaleSummary`.

- [ ] **Step 1: Write the failing tests.**
  - Inline `summary_shapes_estimates`: facts with confirmed 600, initial 500 → `checks[0]` id `Oversold`, value 100, `estimate` true, `uncertainty` per `count_estimate(100, 0.3)`, status `Fail`, empty witnesses. All six ids appear in `CheckId` order.
  - `tests/flow.rs`:
    - `flow_checks_are_estimates`: preset 01 default scenario → every check has `estimate`, `uncertainty.is_some()`, empty `witnesses`; `witness_events` is empty; `checks[0].status == Fail`.
    - `flow_correct_strategies_pass_with_zero_interval`: preset 04 → oversold value 0.0 and `uncertainty == Some({lo: 0, hi: 0})`, status `Pass`; duplicates likewise.
    - `flow_fifo_is_fair`: `tiny(conditional_update)` with ample threads, `scenario(1_000, 100, 10_000)`, 20 s → fairness value ≥ 0.99, status `Pass`.
    - `flow_summary_matches_schema_types`: `serde_json::from_value::<FlashSaleSummary>(summary.sim_summary)` succeeds.
    - `flow_degenerate_scenarios_are_defined` (Review Focus 3): five runs on `tiny()`: stock 0; one buyer; no payment link; `with_pay(…, fail 1.0)`; buyers `timeout_ms` 1. Each check value is finite and ≥ 0, fairness is in [0, 1], and every gauge in every bucket is finite.
    - `flow_extreme_inputs_stay_finite` (Review Focus 3): preset 04 with buyers `count` 4,294,967,295, stock 9,007,199,254,740,991, 60 s → finishes; every counter sum ≤ 2^53 − 1; every gauge finite; `oversold` `Pass`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow && cargo test --locked -p failcraft-sim-flashsale flow::estimates`. Expected: FAIL.
- [ ] **Step 3: Implement** per F11. Latency: every `respond`/`timeout` also records into a run-level `Histogram::<u64>::new_with_bounds(1, max(timeout_ns, 2), 3)` with the same counts.
- [ ] **Step 4: Verify** (first strict clippy run): `cargo test --locked -p failcraft-sim-flashsale -p failcraft-registry && cargo clippy --locked --workspace --all-targets -- -D warnings`. Expected: PASS, no warnings. Exact goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8b: Flow models for the P2b box kinds (gated: P2b closed)

**Gate:** P2b's final review is accepted. Before dispatch, the reconciler replaces each "(landed name)" below with the real module and type names, and splits this task by family if the brief exceeds one reviewer's gate (suggested split: SQL flavours + layouts + pooler + replicas | cache/KV + lock strategies | brokers, workers, outbox, expiry | fakepay flows + P2b faults).

**Files:**
- Create: `sims/flashsale/model/src/flow/{sql.rs,kv.rs,queue.rs,fakepay.rs}`, one per family group in F15
- Modify: `src/flow/server.rs` (route by the landed stock-store, order-store, pooler, replica and queue roles), `src/flow/mod.rs` (`kind_flow_arm`: every P2b kind returns `Ok`), `src/flow/estimates.rs` (feed the P2b claims truth into F11)
- Test: `tests/flow.rs`; `testdata/xval/flashsale.json` (cases `p5`, `p6`, `p7`, `p8` in tier 100k with the base metrics plus the preset's lesson metric)

**Interfaces:**
- Consumes: the landed P2b schema kinds, strategies and roles (landed names); F4/F8 primitives; P2b's new metric IDs (P2b D23) through its extended `Handles`.
- Produces: a flow arm for every P2b `BoxConfig` kind and `StockStrategy` variant, per F15.

- [ ] **Step 1: Write the failing tests**, one directional test per P2b preset, each mirroring that preset's exact story test (P2b plan, preset tests) on the flow engine with `alibaba-2012-mini`:
  - `flow_p5_group_commit_beats_p4_throughput`: Σ confirmed per second before sell-out > preset 04's.
  - `flow_p6_row_per_unit_has_no_hot_lock`: `lock_waits_total{box=<store>}` ≈ 0 (< 1) and oversold `Pass`.
  - `flow_p7_bucketed_can_false_sell_out`: with `probes` 1, `undersold` estimate > 0.
  - `flow_p8_redis_queue_drifts`: consumer-lag gauge > 0 during the spike, and the estimator for cache↔DB drift > 0 when the P2b fault is on.
  - Plus `flow_mysql_rr_naive_loses_updates` (naive RMW on `mysql` under REPEATABLE READ: oversold `Fail`, `errors_total{code="40001"}` == 0) and `every_p2b_kind_builds_on_flow` (each P2b preset builds with `build_flow`).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow`. Expected: FAIL (`no flow model for kind …`).
- [ ] **Step 3: Implement** the F15 rows for P2b, one family at a time, re-running the tests after each.
- [ ] **Step 4: Verify.** `cargo test --locked -p failcraft-sim-flashsale -p failcraft-registry && cargo clippy --locked --workspace --all-targets -- -D warnings`. Expected: PASS; every existing golden unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8c: Flow models for the P2d (Kubernetes) box kinds (gated: P2d closed)

**Gate:** P2d's final review is accepted. The reconciler fills in the landed names (`K8sTopo`, the `k8s/` modules, `K8sSummary`) and reuses P2d's pure HPA maths (`k8s/hpa.rs`) directly. The HPA rules are deterministic arithmetic over utilisation, so the flow calls the same function with fluid utilisation instead of re-implementing it.

**Files:**
- Create: `sims/flashsale/model/src/flow/k8s.rs`
- Modify: `src/flow/server.rs` (time-varying replica-group servers), `src/flow/mod.rs` (`kind_flow_arm`: every P2d kind returns `Ok`), `src/flow/estimates.rs` (fill `FlashSaleSummary.k8s` when P2d's K18 summary exists)
- Test: `tests/flow.rs`; `testdata/xval/flashsale.json` (one tier-100k case per P2d preset, with the base metrics plus `pods_ready_mean` (mean of the P2d pods-ready gauge), rel 0.15, abs 1)

**Interfaces:**
- Consumes: P2d's topology and pure functions (landed names); P2d's metric IDs (K17).
- Produces: flow arms for `cluster`, `deployment`, `autoscaler`, `health_probes`, `gateway`, `service_mesh` and `chaos` per F15.

- [ ] **Step 1: Write the failing tests**, mirroring P2d's story tests on the flow engine:
  - `flow_hpa_scales_up_under_load`: the pods-ready gauge rises within 2 HPA periods of the spike, by at most `max(+100%, +4 pods)` per step (K9).
  - `flow_rolling_update_dips_capacity`: throughput during the rollout window < before it.
  - `flow_liveness_on_db_restarts_pods`: restarts > 0 when the probe checks the DB under lock contention.
  - `flow_sidecar_limit_caps_throughput`: confirmed per second ≤ the sidecar limit / hold.
  - `flow_chaos_latency_shifts_p50`: p50 rises by roughly the injected latency (±20%).
  - `every_p2d_kind_builds_on_flow`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow`. Expected: FAIL.
- [ ] **Step 3: Implement** the F15 rows for P2d.
- [ ] **Step 4: Verify.** As Task 8b Step 4.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Cross-validation suite and calibration

**Files:**
- Create: `testdata/xval/flashsale.json`, `testdata/flashsale/scenarios/{xval-100k,xval-1m}.json`, `sims/flashsale/model/tests/xval.rs`
- Modify: `Makefile` (`xval` target; `ci` runs `$(MAKE) xval` right after `$(MAKE) test`; add `xval` to `.PHONY`), `CONTRIBUTING.md` (a "Flow engine and cross-validation" section: what `make xval` checks, the tolerance policy from Global Constraints, and "a new box ships with an exact model, a flow model and an xval case")
- May modify (calibration only): `sims/flashsale/model/src/flow/*.rs`

**Interfaces:**
- Consumes: `run` / `run_flow`, `preset`, `scenario_file`, `set`, `flow::{CHECK_REL, FAIRNESS_ABS}`.
- Produces: `testdata/xval/flashsale.json` = `{"version":1,"seed":"000000000000002a","tolerances":{"<metric>":{"rel":f,"abs":f}},"tiers":{"100k":{"scenario","design_patch","duration_ms"},"1m":{…}},"cases":[{"name","tier","preset","patch","metrics":[…]}],"known_gaps":[]}` with the F14 values. Task 14's docs table reads this file. Makefile: `xval:` → `cargo test --release --locked -p failcraft-sim-flashsale --test xval -- --ignored --nocapture`.

- [ ] **Step 1: Write the tests** (`tests/xval.rs`):
  - `within_rule` (not ignored): `within(100.0, 104.0, 0.05, 0.0)` true; `within(100.0, 106.0, 0.05, 0.0)` false; `within(0.0, 40.0, 0.3, 50.0)` true.
  - `xval_spec_is_consistent` (not ignored): the file parses; every case's preset, tier and scenario exist; every listed metric has a tolerance; for each `(id, rel)` in `CHECK_REL`, `tolerances["check:<id>"].rel == rel`; `tolerances["check:fairness"].abs == FAIRNESS_ABS`; every tier appears in at least one case; and every preset file in `testdata/flashsale/presets/` appears in at least one case (so a preset added by P2b/P2d without an xval case fails here).
  - `xval_100k` and `xval_1m` (`#[ignore]`): for each case of the tier, build the exact and the flow request (preset + tier patch + case patch + tier scenario + duration, seed from the file), run both, extract the F14 metrics with one function `metrics(summary, buckets) -> BTreeMap<String, f64>`, and compare. Collect every failure, then print a table `case | metric | exact | flow | allowed`, and `assert!(failures.is_empty())`.
- [ ] **Step 2: Feasibility run.** Run `cargo test --release --locked -p failcraft-sim-flashsale --test xval -- --ignored --nocapture`. Record per case: the exact wall time, `events_processed`, `truncated`, and every metric pair.
  - If an exact case is truncated or takes over 60 s, halve that tier's buyers and stock (1m → 500k / 50k) and report it under "Rulings needed". The suite must keep a 100k tier and a tier of at least 500k.
- [ ] **Step 3: Calibration** (at most two rounds). For each failing metric:
  1. Fix bugs against F1–F11 first.
  2. Then only these knobs may change: `RHO_MAX`, `PROBES`, the `h̄` damping (Task 5), the window terms of F8, the replay hold (F5's ponytail upgrade).
  3. Re-run the full tier after each change.
  - Never edit `tolerances` or the exact engine.
  - If it still fails after two rounds, stop with status DONE_WITH_CONCERNS and the table. The controller then rules: widen with the recorded error and reason, or move the metric to `known_gaps` with a reason.
- [ ] **Step 4: Verify.**
  - `cargo test --locked -p failcraft-sim-flashsale --test xval`. Expected: `within_rule` and `xval_spec_is_consistent` PASS; 2 ignored.
  - `make xval`. Expected: PASS. Paste the measured table and the total wall time into the report.
  - `cargo test --locked -p failcraft-sim-flashsale` (all flow behaviour tests still pass after calibration); `cargo test --locked -p failcraft-registry --test golden`. Expected: PASS, exact goldens unchanged.
  - `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/xval testdata/flashsale/scenarios`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Flow presets and flow goldens

**Files:**
- Create: `sims/flashsale/model/tests/flow_presets.rs`, `testdata/goldens/flashsale-flow.json`

**Interfaces:**
- Consumes: the calibrated model (Task 9).
- Produces: golden cases `flow-preset-01-naive-rmw-seed42`, `flow-preset-02-select-for-update-seed42`, `flow-preset-03-optimistic-retry-seed42`, `flow-preset-04-conditional-update-seed42`, `flow-preset-01-naive-rmw-rr-seed42`, plus `flow-preset-<stem>-seed42` for every further preset file in `testdata/flashsale/presets/` once Tasks 8b/8c have landed. Each is preset + `alibaba-2012-mini`, `engine: "flow"`, `duration_ms` 60000, `options {bucket_ms: 100, max_events: 50000000}`, seed `000000000000002a`; RR via `/boxes/3/isolation`. The skeleton holds only `name` and `request` (ruling P2a-12).

- [ ] **Step 1: Write the failing tests** (`flow_presets.rs`, mirroring `presets.rs` on the flow engine):
  - `flow_p1_naive_oversells`: oversold status `Fail`, value > 0, `uncertainty.lo ≥ 1`.
  - `flow_p2_correct_but_slower_than_p4`: oversold value 0 for both; p2 `latency.p99_ns` > p4's.
  - `flow_p3_correct_with_retries`: oversold 0; `retries_total{box="checkout"}` > 0.
  - `flow_p4_all_pass`: every check `Pass` except fairness, which may `Warn`.
  - `flow_p1_rr_aborts`: oversold `Pass`; `errors_total{box="checkout",code="40001"}` > 0.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test flow_presets`. Expected: PASS if Tasks 5–9 hold. A FAIL here is a model regression from calibration: fix it within the Task 9 knobs and re-run `make xval`.
- [ ] **Step 3: Goldens.** Write the skeleton, run `make goldens`, then `git diff --stat testdata/goldens`. Expected: only `flashsale-flow.json` changed (new). If any existing file changed, stop: that is a P5 bug.
- [ ] **Step 4: Verify.**
  - `cargo test --locked -p failcraft-registry --test golden` (PASS).
  - `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test` (every flow golden matches in wasm).
  - `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/goldens/flashsale-flow.json`.
  - Expected: all exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Giant scenarios: story tests, goldens, the 2 s budget

**Files:**
- Create: `sims/flashsale/model/tests/flow_giant.rs`, `testdata/goldens/flashsale-giant.json`
- Modify: `sims/flashsale/model/tests/perf.rs`, `tests/common/mod.rs` (+ `giant_request(id) -> RunRequest`: preset + the case's `design_patch` + scenario, `engine: "flow"`, the case's duration, `bucket_ms`, `max_events` 50,000,000, seed `000000000000002a`)
- May modify: `Cargo.toml` (`[profile.dev.package.failcraft-sim-flashsale]` and `[profile.dev.package.failcraft-engine-flow]` `opt-level = 2`). Only if Step 4 measures the debug golden run above 60 s; report it as a ruling.

**Interfaces:**
- Consumes: `testdata/flashsale/giant.json` (Task 3).
- Produces: golden cases `giant-double11-peak`, `giant-double11-2012`, `giant-double11-waves` (requests from `giant_request`); `make perf` gains `flow_giant_under_two_seconds`.

- [ ] **Step 1: Write the failing tests.**
  - `flow_giant.rs`:
    - `double11_peak_is_capped_by_the_hot_row`: Σ confirmed < 1,000,000 (stock not sold out in 15 min), oversold `Pass`, and buyer `timeout` outcomes > 0. `events_processed == 180_000`.
    - `double11_2012_oversells_massively`: oversold `Fail` with `uncertainty.lo ≥ 1000`.
    - `double11_waves_storms_in_each_wave`: `retries_total{box="checkout"}` > 0 in each of the three wave windows (bucket ranges [0,120), [300,420), [600,720) s), and oversold `Pass`.
  - `perf.rs`: `#[ignore] flow_giant_under_two_seconds`: each giant request runs in < 2 s wall time (release), printing the times.
- [ ] **Step 2: Run** `cargo test --release --locked -p failcraft-sim-flashsale --test flow_giant`. Expected: PASS (or a model gap: fix within the Task 9 knobs, then re-run `make xval`).
- [ ] **Step 3: Goldens.** Write the skeleton, run `make goldens`, then `git diff --stat testdata/goldens`. Expected: only `flashsale-giant.json` is new; nothing else changed.
- [ ] **Step 4: Verify.**
  - `make perf`. Expected: PASS; paste the times (budget: < 2 s each).
  - `time cargo test --locked -p failcraft-registry --test golden`. Expected: PASS. If it runs over 60 s, apply the opt-level override above and re-measure.
  - `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm test`. Expected: PASS. Each giant case stays under Vitest's default 5 s timeout; if one does not, set that test's timeout to 15,000 ms and report it.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: UI package: engine-aware requests, giant setups, estimate formatting

**Files:**
- Modify: `sims/flashsale/ui/src/presets.ts`, `src/results.ts`, `src/metrics.ts`, `src/index.ts`
- Test: `sims/flashsale/ui/test/{presets,results,metrics}.test.ts`

**Interfaces:**
- Consumes: `testdata/flashsale/giant.json` and the giant scenario files (Task 3); TS `Check.uncertainty` (Task 1).
- Produces:
  - `export const EXACT_MAX_BUYERS = 5_000_000`.
  - `export interface ScenarioSetup { design_patch: Record<string, unknown>; duration_ms: number; bucket_ms: number }`.
  - `export interface GiantCase { id; title; teaches; preset; scenario; duration_ms; bucket_ms; design_patch }` and `export const GIANT: GiantCase[]` (from `giant.json`).
  - `SCENARIOS` gains the three giant scenarios; `export const SCENARIO_SETUP: Record<string, ScenarioSetup>` is keyed by scenario id.
  - `presetRequest(id: string, scenario = DEFAULT_SCENARIO, setup?: ScenarioSetup): RunRequest | undefined`. It applies `setup.design_patch` (JSON pointers into the design copy) and `setup.duration_ms` / `bucket_ms`, and sets `engine: scenario.buyers.count > EXACT_MAX_BUYERS ? "flow" : "exact"`.
  - `export function applyPatch<T>(v: T, patch: Record<string, unknown>): T` returns a patched clone and throws `patch: unknown path <ptr>` on a missing parent.
  - `export const ENGINE_LABEL: Record<"exact" | "flow", string> = { exact: "Exact engine", flow: "Flow engine · estimated" }`.
  - `checkValue(c)` returns `≈ <value>` when `c.estimate`.
  - `export function checkInterval(c: Check): string | undefined` returns `90% interval <lo>–<hi>` (counts with `fmtCount`; fairness as whole percents), or undefined without `uncertainty`.
  - `selectStats(buckets, i, ctx)` takes `ctx.engine: "exact" | "flow"`, and every `Stat` gains `estimated: boolean`. `nodeLines(…)` takes the same `engine` and prefixes values with `≈ ` for flow.

- [ ] **Step 1: Write the failing tests.**
  - `presets.test.ts`:
    - `presetRequest picks flow above the exact cap`: with `SCENARIOS["double11-peak"]` and `SCENARIO_SETUP["double11-peak"]` → `engine === "flow"`, `duration_ms === 900000`, `options.bucket_ms === 1000`, `params.design.boxes[2].replicas === 2000`, and the preset object itself is not mutated.
    - `presetRequest stays exact for the default scenario`: `engine === "exact"`.
    - `applyPatch rejects a missing parent`: throws `patch: unknown path /boxes/9/x`.
    - `GIANT lists three cases with known presets and scenarios`.
  - `results.test.ts`:
    - `estimated check values and intervals`: `{id: "oversold", value: 1234, estimate: true, uncertainty: {lo: 900, hi: 1500}}` → `checkValue` `"≈ 1,234"` and `checkInterval` `"90% interval 900–1,500"`.
    - Fairness `{value: 0.873, uncertainty: {lo: 0.82, hi: 0.93}}` → `"≈ 87%"`, `"90% interval 82%–93%"`.
    - An exact check → `checkInterval` undefined and `checkValue` unchanged.
  - `metrics.test.ts`: `estimated stats and checks are marked`: `selectStats(…, {engine: "flow"})` gives every stat `estimated: true`; exact gives false; `nodeLines` for flow starts each value with `≈ `.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/presets.test.ts test/results.test.ts test/metrics.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the Produces list.
- [ ] **Step 4: Verify.** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write sims/flashsale/ui`. Expected: exit 0. The existing wasm-backed tests read the current `packages/engine-wasm/pkg` and are unaffected.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Workspace: engine switch and "estimated" everywhere

**Files:**
- Create: `apps/web/components/workspace/engine-switch.tsx`
- Modify:
  - `apps/web/lib/workspace/doc.ts` (`request.engine` must be `"exact"` or `"flow"`; error `request.engine must be "exact" or "flow"`)
  - `apps/web/lib/workspace/store.ts` (`setEngine(engine)`)
  - `apps/web/lib/workspace/load.ts` (`docFromPreset(id, scenario = DEFAULT_SCENARIO, setup?: ScenarioSetup)` forwards `setup` to `presetRequest`; the `#preset=…&scenario=<id>` path passes `SCENARIO_SETUP[<id>]`)
  - `apps/web/components/workspace/title-row.tsx` (the switch; badge text from `ENGINE_LABEL`; running badge `Running · <engine>`)
  - `apps/web/components/workspace/results/checks-panel.tsx` (header badge `Estimated` for flow, else `Exact counts`; each row shows `checkValue` and, for flow, `checkInterval` under it; footer for flow: `Flow engine: every count is an estimate with a 90% interval.` plus a link `How accurate is it?` → `/docs/flow-engine/`)
  - `apps/web/components/workspace/results/stat-cards.tsx` (`≈ ` before an estimated value; `<span className="sr-only">estimated</span>`)
  - `apps/web/components/workspace/results/events-panel.tsx` (flow: `The flow engine tracks rates, not individual requests, so there are no events to show.`)
  - `apps/web/components/workspace/runs-tab.tsx` (an Engine column: `Exact` / `Flow (estimated)` from the stored request)
  - `apps/web/components/workspace/canvas/smart-box-node.tsx` (passes the engine to `nodeLines`)
- Test: `apps/web/test/{doc,store,load,title-row,results,runs-tab}.test.ts(x)`

**Interfaces:**
- Consumes: Task 12 exports.
- Produces:
  - `EngineSwitch`: a `<fieldset>` with legend `Engine` (visually hidden) and two native radio inputs labelled `Exact` and `Flow (estimated)`, styled as a 40px segmented control with tokens only. It is disabled while running.
  - Store `setEngine(engine: "exact" | "flow"): void` changes only `doc.request.engine` and autosaves like any edit.
  - The UI never changes the engine except through this control (Global Constraints: no implicit input changes).

- [ ] **Step 1: Write the failing tests.**
  - `doc.test.ts`: `parseDoc accepts engine flow`; `parseDoc rejects engine "fast"` with `request.engine must be "exact" or "flow"`.
  - `store.test.ts`: `setEngine marks results stale and keeps the doc otherwise identical`: after a finished exact run, `setEngine("flow")` → `isStale` true and `canonical({...doc, request: {...doc.request, engine: "exact"}})` equals the original.
  - `load.test.ts`:
    - `giant deep link builds a flow request`: `#preset=04-conditional-update&scenario=double11-peak` → `engine === "flow"` and checkout `replicas === 2000`.
    - `share link round-trips engine flow`: encode then decode a flow doc → `request.engine === "flow"`.
  - `title-row.test.tsx`:
    - `engine switch sets the engine`: clicking `Flow (estimated)` calls through to `doc.request.engine === "flow"`, and the badge reads `Flow engine · estimated`.
    - `the switch is disabled while running`.
    - `giant scenario on the exact engine shows the flow hint`: a run error `scenario: buyers.count must be ≤ 5000000 for the exact engine; use the flow engine for larger runs` renders in the alert.
  - `results.test.tsx`: `flow run labels every number as estimated`: with a flow summary fixture (every check `estimate: true`), the checks header shows `Estimated`, a row shows `≈ 1,234` and `90% interval 900–1,500`, each stat card value has the `≈` prefix plus the sr-only text `estimated`, and the events panel shows the no-events copy.
  - `runs-tab.test.tsx`: `runs tab names each run's engine`: one exact and one flow record → cells `Exact` and `Flow (estimated)`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/doc.test.ts test/store.test.ts test/load.test.ts test/title-row.test.tsx test/results.test.tsx test/runs-tab.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** the Files list. Neutral grey is the "estimated" tone (`Badge` default variant); never amber, which is reserved for warn (DESIGN.md colour rule).
- [ ] **Step 4: Verify.** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write apps/web/lib apps/web/components apps/web/test`. Expected: exit 0. Do not build `apps/web` in this task (see Parallel groups).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Site, docs, wasm contract, end-to-end

**Files:**
- Modify:
  - `apps/web/app/scenarios/page.tsx`: an `h2` `Giant scale` section after `Design presets`. One card per `GIANT` case: the title, `Teaches: …`, `Flow engine · estimated`, and `OpenInWorkspace` with `workspaceHref(case.preset, case.scenario)`.
  - `apps/web/content/docs/meta.json`: `pages` gains `"flow-engine"` after `"concepts"`.
  - `apps/web/app/docs/[[...slug]]/page.tsx`: `components={{ ...defaultMdxComponents, XvalTable }}`.
  - `apps/web/e2e/{workspace,scenarios,docs,a11y}.spec.ts`; `DESIGN.md` (an "Estimated numbers" rule: `≈` prefix, an `Estimated` badge in neutral grey, a 90% interval line, sr-only "estimated"; never amber).
- Create:
  - `apps/web/content/docs/flow-engine.mdx`, frontmatter `title: Flow engine`, `description: How Failcraft estimates giant-scale runs, and how close it stays to the exact engine.` Sections: what the flow engine models (rates, queues, race windows, F4/F8 in plain words), what it does not (individual requests, witnesses, request tokens), how checks are estimated (the 90% interval and the status rule), and "Agreement with the exact engine" with `<XvalTable />`.
  - `apps/web/components/docs/xval-table.tsx` renders `testdata/xval/flashsale.json`'s `tolerances` and `known_gaps` as a table (metric, allowed difference `max(abs, rel × exact)`).
  - `sims/flashsale/ui/test/flow-contract.test.ts`.

**Interfaces:**
- Consumes: Tasks 9–13; a rebuilt engine (`make engine-assets`).

- [ ] **Step 1: Write the failing tests.**
  - `flow-contract.test.ts` (uses `loadEngine()` from `test/wasm.ts`):
    - `flow summary validates against the summary schema`: run `presetRequest("01-naive-rmw")` with `engine: "flow"` and `duration_ms` 10000 → `parseSummary(summary.sim_summary)` is non-null and every check has `estimate === true`.
    - `exact rejects a giant scenario with the flow hint`: the `double11-peak` request with `engine: "exact"` throws `/use the flow engine/`.
  - `e2e/workspace.spec.ts`:
    - `flow run is labelled estimated`: open preset 01, choose `Flow (estimated)`, Run → the status reaches done; the badge text is `Flow engine · estimated`; the checks header is `Estimated`; the oversold row contains `≈` and `90% interval`.
    - `a giant flow run can be cancelled`: open `#preset=04-conditional-update&scenario=double11-peak`, Run, then `Cancel run` within 300 ms → the run status returns to idle and Run is enabled within 2 s.
    - `giant deep link runs on flow`: the same link → Run → done within 15 s; no `Exact engine` badge anywhere.
  - `e2e/scenarios.spec.ts`: `giant scale cards link into the workspace`: three cards under `Giant scale`, each with an href ending in `#preset=…&scenario=double11-…`.
  - `e2e/docs.spec.ts`: `/docs/flow-engine/` has an `h1` `Flow engine` and a table with an `orders_confirmed` row.
  - `e2e/a11y.spec.ts`: add `/docs/flow-engine/` to the audited pages.
- [ ] **Step 2: Run.**
  - `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/flow-contract.test.ts`. Expected: PASS. This pins Tasks 3 and 8 in wasm; a FAIL means one of them regressed.
  - `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace scenarios docs a11y`. Expected: FAIL on the giant-scale cards and the `/docs/flow-engine/` tests (neither exists yet).
- [ ] **Step 3: Implement** the Files list.
- [ ] **Step 4: Verify.**
  - `PATH=/opt/homebrew/bin:$PATH make e2e`. It builds the site and runs every spec, including the determinism replay of every flow and giant golden in Chromium, Firefox and WebKit. Expected: PASS.
  - `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm typecheck && PATH=/opt/homebrew/bin:$PATH rtk bypass pnpm lint`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: Close: full CI, perf, cross-validation

**Files:**
- Modify: only what a failing gate demands, inside P5's own paths. Report every such edit.

- [ ] **Step 1: Run** `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: PASS. This covers fmt, workspace clippy (with the float-maths ban), schema-check, `make test` (Rust, wasm, client, UI and web unit tests), `make xval`, typecheck, lint and e2e.
- [ ] **Step 2: Run** `make perf`. Expected: P2a's `default_scenario_under_one_second` and Task 11's `flow_giant_under_two_seconds` pass. Paste the times.
- [ ] **Step 3: Confirm goldens.** `git diff --stat testdata/goldens/toy-dists.json testdata/goldens/toy-single-queue.json testdata/goldens/flashsale-presets.json`. Expected: no output.
- [ ] **Step 4: Report** the xval table from the last `make xval`, any tolerance rulings, and any `known_gaps` entries.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

One shared working tree, so "parallel-safe" means disjoint files, no interface dependency, and neither task's commands compile or read under `--locked` anything the other is editing.

- **Wave 1:** Task 1 alone. It edits `schema/` and `engine/core`, which every later task compiles.
- **Wave 2:** Task 2 alone. It adds a workspace member and rewrites `Cargo.lock`.
- **Wave 3:** Task 3 alone. It edits the registry, `validate.rs`, `lib.rs`, `metrics.rs` and creates the giant data that Task 12 imports.
- **Wave 4:** two lanes in parallel.
  - **Lane A (Rust, strictly sequential:** they share `src/flow/*`, `tests/flow.rs` and `tests/common/mod.rs`): 4 → 5 → 6 → 7 → 8 → [8b if P2b closed] → [8c if P2d closed] → 9 → 10 → 11. Calibration (Task 9) comes before any flow golden (Tasks 10–11), so goldens are written once.
  - **Lane B (web, sequential):** 12 → 13. Disjoint from lane A: they touch only `sims/flashsale/ui` and `apps/web`, run Vitest and typecheck only, and never run `make engine-assets` or build `apps/web`. Lane A's Task 10 and 11 run `make engine-assets`, which rewrites `packages/engine-wasm/pkg` and `apps/web/public/engine/`. Task 12's suite reads that pkg, so **Task 12 must not run while Task 10 or 11 runs `make engine-assets`**: the controller sequences those two steps.
- **Wave 5:** Task 14. It needs Tasks 9, 11 and 13.
- **Wave 6:** Task 15.

**Not parallel, although their files are disjoint:**
- Task 1 ∥ Task 12: Task 12 needs the regenerated TS types.
- Anything ∥ Task 14 or 15: both run workspace-wide `make e2e` / `make ci`.

**Cross-phase:**
- P5's Rust lane shares `schema/`, `engine/registry`, `sims/flashsale/model/` and `Cargo.*` with P2b/P2c/P2d. Never run a P5 Rust task beside a P2b/P2c/P2d task.
- Tasks 13 and 14 share `components/workspace/*`, `app/scenarios/page.tsx` and `e2e/*` with P3b and P10. Serialize them against any P3b/P10 task that edits those files or builds `apps/web`.
- P7 (calibration) starts after Task 15.

---

## Self-review notes

- **Spec coverage:**
  - §8.4 flow engine (rates, fluid/queueing, time-stepped) → F1–F10, Tasks 2–7.
  - Per-box throughput, utilisation, queue length, approximate latency percentiles → F12, Tasks 5–8.
  - Estimated violations with uncertainty → F8, F11, Task 8.
  - Every box needs a flow model → P2a kinds in Tasks 3–8. P2b and P2d kinds (handed to P5 by their plans) in F15 and gated Tasks 8b/8c. The exhaustive match (Task 3) and `xval_spec_is_consistent`'s every-preset rule (Task 9) keep any kind or preset from slipping through. P2c ownership is open until its plan exists.
  - Cross-validation at about 100k–1M for every preset with per-metric tolerances → F14, Task 9.
  - "UI can show exact vs flow agreement" → the docs `XvalTable` linked from the checks panel (Tasks 13–14). Per-scenario live agreement is not built (YAGNI); add it when a scenario page needs it.
  - Determinism rules → Global Constraints, the Task 1 clippy ban, and goldens on every target (Tasks 10, 11, 14).
  - Flow ≤ 2 s → `MAX_FLOW_TICKS`, Task 11 perf.
  - §4 labels of origin → Tasks 12–14.
  - §6.2 step 8 (switch to flow for giant scale; results labelled) → Tasks 13–14.
  - §7.5 (flow checks are estimates with stated uncertainty) → F11.
  - §7.7 (every valid design runs on both engines) → Task 3 validation; flow lifts only the exact memory caps.
- **Type consistency:** `FlowFacts` (T5) is read by T6–T8 under the same field names. `CHECK_REL` / `FAIRNESS_ABS` (T8) are asserted against the xval file (T9). `ScenarioSetup` / `SCENARIO_SETUP` (T12) are consumed in `load.ts` (T13). The giant case shape (T3) is read by Rust `giant_request` (T11) and TS `GIANT` (T12). `ENGINE_LABEL` (T12) is used by the title row (T13).
- **Known risk:** the cross-validation tolerances are informed guesses until Task 9's first measured run. The calibration policy bounds what may change, and every widening is a recorded ruling.
