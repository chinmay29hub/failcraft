# Failcraft P2a: FlashSale Core (Exact Engine) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship sim `"flashsale"`: an exact, deterministic model of buyers → load balancer → checkout → Postgres → payment. It covers stock strategies 1–4 under READ COMMITTED, REPEATABLE READ and SERIALIZABLE, plus all six §7.5 correctness checks with witness events. Presets 1–4, goldens and conformance vectors come with it, and it runs natively, in wasm and in every browser.

**Architecture:**

- Schema types go in a new `failcraft-schema` module `flashsale`. Inputs use `deny_unknown_fields`.
- New crate `failcraft-sim-flashsale` (`sims/flashsale/model`) holds:
  - target-agnostic validation: graph rules, a role table and a capability matrix;
  - one `Model` implementation, built from slab entities (`Vec` + `u32` ids), FIFO resources, a row-lock manager and a statement pipeline with Postgres isolation semantics;
  - a truth ledger that turns run state into checks and witnesses.
- The sim registers in the fix wave's `failcraft-registry`. The existing golden harness (Rust, wasm, client, and e2e via `/lab/run/`) picks up `testdata/goldens/flashsale-presets.json` automatically.

**Tech Stack:** Rust 1.99.1 (edition 2024), serde + schemars 1.2, rand_xoshiro 0.8, libm 0.2, hdrhistogram 7.6, wasm-bindgen 0.2.130. Vitest 5 and Playwright 1.65 via the existing harness. Node 26.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §7.1–7.5, §7.7, §8.3, §8.4 and §9. **Brief (binding):** [`2026-11-29-failcraft-p2a-architecture-brief.md`](2026-11-29-failcraft-p2a-architecture-brief.md). **Roadmap:** [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md).

**Out of scope** (the schema takes each of these later as new enum variants or optional fields, not rewrites):

- **P2b:** MySQL, distributed SQL, PgBouncer, replicas, Valkey/Lua, queues/workers/outbox/reconciler, reservation TTL/expiry service, lock strategies, full fakepay, presets 5–8.
- **P2c:** edge boxes (CDN, WAF, rate limiter, waiting room, lottery), bots, the fault timeline (`Scenario.faults`), presets 9–10.
- **P2d:** Kubernetes boxes.
- **P5:** the flow engine.
- **P3:** any UI. No UI work happens in P2a, and `/lab/toy` stays as it is.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Leave all changes in the working tree. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** every JS command runs with `PATH=/opt/homebrew/bin:$PATH` (Node 26).
- **License:** Apache-2.0 for all project code. Dependencies must be OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0). P2a adds no third-party crates. The sim crate depends directly only on `libm` and `hdrhistogram` (both already locked), and takes `Xoshiro256PlusPlus` and `rand_core` from `failcraft_engine_core`. `Cargo.lock` gains only the `failcraft-sim-flashsale` workspace entry. The first plain (non-`--locked`) cargo command of Tasks 3 and 13 writes it, and the `make` targets, which use `--locked`, need it written first.
- **Formatting:** `make ci` runs `cargo fmt --check` and `biome check .`, and biome also formats `testdata/**/*.json`. Before reporting, run `cargo fmt -p <each crate you touched>` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the JS/TS/JSON paths you touched>`. Scope both to your own paths, because other tasks may be editing in parallel.
- **Determinism:** the same request (sim, params, seed, duration, options) and engine version must give an identical `result_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit. The same holds for `output_hash` (fix wave).
- **Time:** virtual time is integer nanoseconds (`u64`). No `f64` time inside the engine.
- **Maths:** no platform transcendental maths in engine logic. Use the `libm` crate (`libm::log`, `libm::exp`, `libm::sqrt`, `libm::cos`).
- **Ordering:** never iterate a `HashMap`/`HashSet` in engine logic. Use `BTreeMap`/`Vec`.
- **Seeds:** serialized as **16-char lowercase hex strings** (`"000000000000002a"`), never as JSON numbers.
- **Metric IDs:** `name{label="value",...}`, labels sorted by key. With no labels, just `name`.
- **JS number limit:** `u64` JSON fields must stay ≤ 2^53 − 1.
- **Inputs:** every input type has `#[serde(deny_unknown_fields)]` (ruling R17). Output types stay lenient.
- **Hot path:** `Model::handle` must not heap-allocate per event:
  - entities live in `Vec` slabs addressed by `u32` ids, reserved at init;
  - metric handles are registered once in `init`;
  - RNG streams are owned by entities and boxes;
  - no `String`/`format!` after `init`. Building the summary at the end may allocate.
- **No panics on input:** every invalid design, scenario or request yields `Err(String)` naming the box id. `build` never panics.
- **Common random numbers:** buyer arrivals and behaviour draws depend only on seed + scenario, never on the design.

## Review Focus

These are the inputs most likely to break things for a real user that no feature test would naturally cover. Each one has a pinned test in the owning task.

1. **Hostile or malformed designs pasted from a share link or file:** cycles, dangling links, duplicate ids, unsupported strategies, zero replicas, probabilities outside [0, 1], unknown fields. Each must give one clear error naming the box id, never a panic or a wasm trap. Tests: Task 3 `rejects_invalid_designs`, Task 13 wasm `invalid flashsale design throws and the instance stays usable`.
2. **Capacity misconfiguration** (`replicas × pool_size > max_connections`). Users expect `too_many_clients` errors and a run that still finishes, not a hang or silent success. Test: Task 7 `too_many_clients_surfaces_and_run_finishes`.
3. **Retry storms that never converge:** REPEATABLE READ on a hot row with `backoff: none`, plus uncapped compensating transactions. The run must end on its own with every buyer resolved, or report `truncated` at `max_events`, never spin forever. Tests: Task 7 `rr_hot_row_no_backoff_terminates`, Task 8 `restores_always_land`.
4. **Degenerate scenarios:** `stock: 0`, one buyer, no per-user limit, no payment link. Checks must stay well defined. Zero stock means every buyer is sold out, `undersold` = 0 and fairness passes vacuously at 1.0. Test: Task 10 `degenerate_scenarios_have_defined_checks`.
5. **Runs cut off mid-flight** (`duration_ms` shorter than the drain). Pending orders and in-flight payments must not show up as false `payment_order_match` or `oversold` failures. Test: Task 10 `cut_off_run_judges_only_settled_state`.

A sixth case, the `buyers.count` cap boundary (5,000,000 accepted, 5,000,001 rejected), is validated without running. Test in Task 3.

## Assumed P1 API — reconciled on 2026-11-29

Each line was checked against the landed P1 and fix-wave code: `engine/core/src`, `engine/registry`, `engine/wasm/src`, `schema/src`, `sims/toy/model`, `testdata/goldens`, the wasm/client/e2e harness and the `Makefile`. The table below now records the landed shape, and every task uses these names.

**Changelog (2026-11-29):**

- **Shared validator renamed.** There is no `validate_request`. The validator is `EngineOptions::from_request`.
  - Per carried ruling R21, the registry now calls it once for every request (Task 0) and passes the result to the sim. Every sim builds with `build(req: &RunRequest, opts: EngineOptions, engine_version: &str)`.
  - `parse_and_validate` no longer touches options and returns `(FlashSaleParams, Topology)`. Tests build through `try_build` in `tests/common` (Task 6).
- **Registry shape.** `sims()` returns `Vec<&'static str>`. Each sim is one row of the private `SIMS: &[(&str, Build)]` table, so Task 13 has no dispatch arm to add.
- **Goldens.** The landed runner is already `engine/registry/tests/golden.rs`, and `make goldens` already rewrites every file.
  - Task 13 therefore drops its per-sim fallback (`sims/flashsale/model/tests/golden.rs` plus an extra Makefile line).
  - `UPDATE_GOLDENS=1` writes `engine_version`, `events_processed`, `output_hash` and `result_hash` into each case, so the skeleton needs only `name` and `request`.
- **Stream type.** `failcraft_engine_core` re-exports `Xoshiro256PlusPlus` and `rand_core`. The sim crate drops its `rand_xoshiro` dependency and takes `serde_json` from the workspace.
- **JS harness.** The wasm and client tests flatten every case into one `goldens` array; there is no `goldenFiles`. `flashsale-presets.json` sorts before the toy files and would become `goldens[0]`, so Task 0 pins the toy-specific tests to a toy case.
- **Confirmed unchanged:**
  - `Model`, and `Ctx` with the uncached `stream`;
  - the metric handle API, `Engine` and truncation;
  - `RunSummary` and `EngineInfo.protocol_version`;
  - the golden file format and the generic runner;
  - the schema export mechanism and `float_roundtrip`.
- **Carried P1 items** R20, R21 and R23 now live in the new Task 0. Preset ids follow the content contract (`03-optimistic-retry`).

| Item | Landed shape |
|---|---|
| Model trait | `failcraft_engine_core::Model { type Event: Traceable; fn init(&mut self, ctx: &mut Ctx<Self::Event>); fn handle(&mut self, ctx: &mut Ctx<Self::Event>, event: Self::Event); fn sim_summary(&self) -> serde_json::Value }` |
| Ctx | `now() -> SimTime`<br>`schedule_at(SimTime, E)` (a past time is clamped to now)<br>`schedule_in(u64, E)` (saturating)<br>cached `rng(&mut self, key: &str) -> &mut Xoshiro256PlusPlus`: one map lookup per call, so keep it off hot paths<br>**uncached** `stream(&self, key: &str) -> Xoshiro256PlusPlus`: the same sequence as `rng(key)`, with separate state. Two entities on one key draw identical numbers, so every entity gets its own key (R20)<br>`pub metrics: Metrics` |
| Metric handles | `Metrics::counter(&mut self, id: &str) -> CounterId`<br>`gauge(id) -> GaugeId`<br>`histogram(id) -> HistId` (Copy `u32` newtypes, idempotent per id; histograms keep 3 significant figures)<br>Recording: `inc(CounterId, u64)`, `set_gauge(GaugeId, f64)`, `observe_ns(HistId, u64)`<br>A counter or histogram appears in a bucket only if it was recorded in that bucket. A gauge appears once set and carries forward<br>`metric_id(name, &[(k, v)]) -> String` sorts the labels |
| Engine | `Engine::new(model, seed: Seed, sim: &str, engine_version: &str, opts: EngineOptions)` (calls `model.init`)<br>`step(u64) -> StepOutcome` (`Running` \| `Finished { truncated }`)<br>`take_buckets() -> Vec<BucketSnapshot>`<br>`summary() -> RunSummary`<br>`model() -> &M`, `now() -> SimTime`, `events_processed() -> u64`<br>`EngineOptions { end: SimTime, max_events: u64, bucket_ns: u64 }`; the run window is `[0, end)` |
| Truncation | A truncated run reports `end_time_ns = now + 1` (saturating) |
| Shared validator | `EngineOptions::from_request(req: &RunRequest) -> Result<EngineOptions, String>` (engine-core). It checks:<br>• `schema_version == SCHEMA_VERSION`<br>• `options.bucket_ms > 0`<br>• `duration_ms ≤ MAX_DURATION_MS` (9,007,199,254 ms, from `failcraft_schema`)<br>• `⌈duration_ms / bucket_ms⌉ ≤ MAX_BUCKETS` (1,000,000, from engine-core)<br>It then maps the request to `EngineOptions`. It does not check `sim` or `engine`: each sim checks `engine` and its own params. After Task 0, only the registry calls it |
| Summary | `RunSummary { engine_version, sim, seed, end_time_ns, events_processed, truncated, result_hash, output_hash, sim_summary }` |
| Re-exports | `failcraft_engine_core::{Ctx, Engine, EngineOptions, MAX_BUCKETS, Model, StepOutcome, Traceable, SampleNs, SimTime, DynRunner, Metrics, CounterId, GaugeId, HistId, metric_id, splitmix64, fnv1a64, TraceHasher, RngStreams, unit_f64, Xoshiro256PlusPlus, rand_core}`<br>`rand_core` is 0.10. The RNG trait is `rand_core::Rng` (`next_u64`), and seeding is `rand_core::SeedableRng` |
| Sim crate pattern (toy) | Takes its streams (`ctx.stream`) and metric handles (`ctx.metrics.counter(&metric_id(..))`) in `init`, and owns them<br>Today: `build(req, engine_version)`. After Task 0: `build(req: &RunRequest, opts: EngineOptions, engine_version: &str) -> Result<Engine<_>, String>`<br>Cargo deps: path deps on engine-core and schema, plus `serde_json.workspace = true` |
| Registry | Crate `failcraft-registry` at `engine/registry`:<br>`pub const ENGINE_VERSION: &str` (the workspace version)<br>`pub fn sims() -> Vec<&'static str>`<br>`pub fn create_runner(request_json: &str) -> Result<Box<dyn DynRunner>, String>`, with errors `invalid request: …` and `unknown sim: <id>`<br>A private table `const SIMS: &[(&str, Build)]`, one row per sim<br>After Task 0: `type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>`, and `create_runner` validates options before it looks up the sim<br>`engine/wasm`'s `engine_info().sims` comes from `sims()` |
| EngineInfo | `{ engine_version, schema_version, protocol_version: u32, sims }` |
| Goldens | File format: `{"cases":[{"name","engine_version","request","result_hash","output_hash","events_processed"}]}`, with keys written sorted<br>`engine/registry/tests/golden.rs` runs every case of every `testdata/goldens/*.json` (sorted by file name) through `create_runner`<br>`make goldens` = `UPDATE_GOLDENS=1 cargo test --locked -p failcraft-registry --test golden`. It writes the four result fields into every case of every file |
| Generic runner | `/lab/run/#<base64url(RunRequest JSON)>` renders `data-testid` `status` (`Done` when finished), `result-hash`, `output-hash` and `events`<br>`packages/engine-wasm/test/determinism.test.ts` and `packages/engine-client/test/client.test.ts` flatten every case into one `goldens` array<br>`apps/web/e2e/determinism.spec.ts` sends every file through `/lab/run/` |
| Schema export | `schema/src/bin/export_schemas.rs` keeps the `files` array of `(name, render::<T>())`<br>`packages/schema-ts/scripts/gen.mjs` keeps the `names` array. It merges `$defs` and throws `conflicting $defs.<X>` on duplicates that are not identical<br>`packages/schema-ts/src/index.ts` re-exports types from `./generated` |
| serde_json | `float_roundtrip` comes through `[workspace.dependencies]`; member crates use `serde_json.workspace = true` |

## Design decisions this plan fixes (brief "planner decides" + gap rulings)

**D1. Arrival patterns.** Each buyer draws one value `u` from stream `"arrivals"`, in buyer-id order. `W` is `window_ms` × 10^6 ns.

| Pattern | Arrival time |
|---|---|
| `spike` | Front-loaded triangular density: `t = W·(1 − libm::sqrt(1 − u))` |
| `uniform` | `t = W·u` |
| `waves` | Buyer `i` joins wave `k = i mod count`: `t = k·(window+gap) + W·(1 − sqrt(1 − u))`, where window and gap are in ns |

All times are floored to whole ns.

**D2. Buyer behaviour (common random numbers).** At init, every buyer `i` gets its own stream `buyer/{i}` from `ctx.stream`. It immediately draws, in this order:

1. a `think_time` sample;
2. one `unit_f64` for the double-click (`u < double_click_prob`);
3. a `double_click_delay` sample.

The stream is stored in the buyer. The k-th client retry's jitter is the next draw, so it is identical in every design.

- `first_send = arrival + think`.
- **Rank** is the position in the list sorted by `(first_send, buyer id)`. Fairness therefore judges the system, not think time.

*Ponytail:* a stream costs 32 bytes per buyer, so 1M buyers use 32 MB. If memory matters (P2 perf), re-derive the stream from the key plus a draw count.

**D3. Gap ruling: `BuyersSpec.timeout_ms: u32`** (the client request timeout) is added. Without it, "retry on timeout" has no meaning.

- After a client timeout, server-side work continues.
- The retry reuses the idempotency key. This is the classic duplicate-order path when idempotency is off.

**D4. Gap ruling: `payment_window_ms` is the order hold window.** The payment call's deadline is `min(payment.timeout_ms, payment_window_ms)` after the call starts.

- In P2a the call starts at order creation, so the window only bites when it is shorter than the timeout.
- P2b's reservation-expiry box takes this field over.

**D5. Checkout flow per attempt.** The thread is held for the whole flow:

1. Take a thread (FIFO).
2. Idempotency check (free of cost).
3. Take a pool connection (FIFO).
4. Purchase transaction.
5. Release the connection.
6. If an order was created and a payment link exists: call payment, re-acquire a connection, then run the confirm transaction or the cancel+restore transaction, and release.
7. Respond.

With **no payment link**, the order is inserted as `confirmed` inside the purchase transaction.

Each attempt has exactly one `app_time`, spent holding the thread:

- **naive / select_for_update / optimistic:** between the read and the write;
- **conditional_update:** before the UPDATE (it has no read).

Restores use the same placement. The LB, the idempotency lookup and the network cost nothing in P2a.

**D6. Resources.**

- **Pools** open connections lazily through the Postgres gate. Once opened, a connection is never closed.
- **Gate full:** connect fails at once with `too_many_clients`.
- **`db_timeout_ms`** bounds the pool wait and each non-COMMIT statement's wait for a lock or the CPU, measured from the request. A COMMIT always completes.
- **`serializable`** is modelled as `repeatable_read`: first-updater-wins with 40001. *Ponytail:* SSI rw-antidependency tracking is not modelled. It is equivalent for single-row workloads; add it in P2b if multi-row transactions arrive.

**D7. Retries.**

- `max_attempts` counts total tries and must be ≥ 1.
- **Checkout `RetryPolicy`:** re-runs a purchase transaction on `40001`, `timeout` or `too_many_clients`, with a fresh transaction and connection.
- **Optimistic conflicts** (0 rows) re-run after the checkout backoff, up to `max_retries`, then the buyer gets `error`. This makes jitter policies matter for preset 3.
- **Compensating transactions** (confirm, cancel+restore) retry on any DB error with the checkout backoff and **no attempt cap**. They must land; P2b's reconciler replaces this.
- **`unique_violation`** is never retried. The buyer gets `limit_exceeded`.
- **Buyer `RetryPolicy`:** applies to `error` and client timeout. Business outcomes (`ok`, `sold_out`, `payment_failed`, `limit_exceeded`) end the buyer.
- **Double-click:** a one-shot extra attempt with the same key. It never retries.

**D8. Idempotency (on).**

- The key is `(buyer, intent 0)`.
- The table stores business outcomes. An `error` outcome deletes the key, so a client retry re-executes.
- A request that finds the key in flight holds its thread and waits.
- Waiters get the owner's outcome.

**D9. Per-user limit.**

- `naive` is a `SELECT count` statement, the first in the purchase transaction. It counts committed non-cancelled orders visible to the statement's snapshot.
- `unique_constraint` is checked at INSERT against any non-cancelled, non-aborted order of the buyer (committed or in flight). Validation requires `per_user_limit == Some(1)` on every SKU.

**D10. Truth.**

- `true_remaining = initial − (orders created) + (restores committed)`.
- Both changes happen **at commit**, the same instants at which the row changes. So for correct strategies, row value == truth at every instant.
- A "sold out" decision is an **undersell** iff the truth *at the instant the deciding statement observed the stock* was > 0.

**D11. Checks.**

| Check | Value | Status |
|---|---|---|
| `oversold` | Σ_sku max(0, confirmed − initial) | `fail` if value > 0 |
| `undersold` | false sold-out decisions | `fail` if value > 0 |
| `duplicate_orders` | Σ_key max(0, confirmed − 1) | `fail` if value > 0 |
| `per_user_limit` | buyers with confirmed > limit | `fail` if value > 0 |
| `payment_order_match` | settled mismatches | `fail` if value > 0 |
| `fairness` | share of winners with rank < initial stock of SKU 0; 1.0 when nobody won | **never fails**: `warn` < 0.90, else `pass` |

- Witness lists only appear on failing or warning checks, capped at 100 each.
- Pending orders at the end of the run are in flight and are not judged.

**D12. Witnesses.**

| Check | Each witness |
|---|---|
| Lost update | `[read_A, read_B, write_A, write_B]`, where A is the row's last committed writer and B is the committer whose write's `read_version ≠ row.version` |
| Undersold | `[read, rejected]` |
| Duplicates / per-user | The `order_created` events of the offending confirmed orders |
| Payment mismatch | `[order_created, payment_captured]` for a capture on a cancelled order; `[order_created]` for a confirmed order with no capture |
| Fairness | `[order_created]` of out-of-cutoff winners |

**D13. Default scenario** (`testdata/flashsale/scenarios/alibaba-2012-mini.json`):

| Area | Values |
|---|---|
| SKUs | `[{id:"sku-0", stock:500, per_user_limit:1}]` |
| Buyers | `count 2000`<br>`arrival spike{window_ms:2000}`<br>`double_click_prob 0.05`<br>`double_click_delay uniform{50 ms..300 ms}`<br>`think_time constant{0}`<br>`retry {max_attempts:3, backoff: full_jitter{base_ms:200, cap_ms:2000}}`<br>`timeout_ms 10000` |
| Payment | `payment_window_ms 900000` |

**D14. Preset design defaults** (identical across 1–4 except the strategy):

| Box | Settings |
|---|---|
| `buyers` | — |
| `lb` | `round_robin` |
| `checkout` | `{replicas:2, threads_per_replica:8, pool_size:10, app_time: log_normal{median 2 ms, σ 0.5}, idempotency:true, per_user_limit_check:"unique_constraint", db_timeout_ms:5000, retry:{max_attempts:3, backoff: exponential{base_ms:50, cap_ms:500}}}` |
| `pg` | `{isolation:"read_committed", max_connections:100, cpu_cores:4, stmt_time: exponential{300 µs}, commit_time: exponential{1 ms}}` |
| `pay` | `{latency: log_normal{median 120 ms, σ 0.4}, fail_prob:0.02, timeout_ms:2000}` |

Strategies:

- `01-naive-rmw`: `naive_rmw`
- `02-select-for-update`: `select_for_update`
- `03-optimistic-retry`: `optimistic{max_retries:5}`
- `04-conditional-update`: `conditional_update`

Golden and preset runs use `duration_ms: 60000`, `bucket_ms: 100` and seed `000000000000002a`.

**D15. Undersell demonstration.**

- **Scenario:** `testdata/flashsale/scenarios/undersell-demo.json`:
  - stock 25, no per-user limit;
  - 400 buyers, `uniform{window_ms:8000}`;
  - no double-clicks, think time 0;
  - `retry{1, none}`, `timeout_ms 30000`.
- **Design:** preset 01 with `payment = {latency: exponential{100 ms}, fail_prob: 0.2, timeout_ms: 5000}`.
- **Why it works:** decrements are sparse (few D–D races), while scrambled payment completions make naive restores race each other (R–R lost restores leave row < truth).
- **Seed:** pinned by the scan step in Task 12.

**D16. Performance smoke.** An `#[ignore]` release test runs the default scenario on preset 04 and asserts < 1 s wall time. It runs through `make perf`, which is not part of `make ci` (timing flake). The real < 200 ms budget is tracked in P2 perf work.

---

## File Structure

```
Cargo.toml                                   # + member "sims/flashsale/model"
Cargo.lock                                   # + failcraft-sim-flashsale entry (written by cargo; no third-party crates)
Makefile                                     # + target `perf`
CONTRIBUTING.md                              # output_hash wording (Task 0); repo map + flashsale paths, `make perf` (Task 14)
engine/core/src/engine.rs                    # Ctx::stream doc (Task 0, R20)
engine/registry/{Cargo.toml,src/lib.rs}      # central EngineOptions::from_request (Task 0, R21); + flashsale row (Task 13)
sims/toy/model/src/lib.rs, tests/analytic.rs # build(req, opts, engine_version) (Task 0, R21)
packages/engine-wasm/test/determinism.test.ts  # toy pin + version from goldens (Task 0); + flashsale error/info tests (Task 13)
packages/engine-client/test/client.test.ts     # toy pin + version from goldens (Task 0)
schema/src/lib.rs                            # + pub mod flashsale; re-exports
schema/src/flashsale/mod.rs                  # Ident, FlashSaleParams; re-exports
schema/src/flashsale/design.rs               # Design, BoxSpec, BoxConfig, Link, Role, enums, StockStrategy, RetryPolicy, Backoff
schema/src/flashsale/scenario.rs             # Scenario, Sku, BuyersSpec, Arrival
schema/src/flashsale/output.rs               # FlashSaleSummary, Check, DomainEvent, kinds, SkuOutcome
schema/src/bin/export_schemas.rs             # + flashsale-params / flashsale-summary
schema/generated/flashsale-{params,summary}.schema.json   # generated
packages/schema-ts/scripts/gen.mjs, src/index.ts, src/generated.ts, test/types.test.ts
sims/flashsale/model/
  Cargo.toml
  src/lib.rs         # SIM_ID, build(), pub use
  src/validate.rs    # graph rules, ROLE_TABLE, CAPABILITIES, value checks -> Topology
  src/entities.rs    # Buyer/Attempt/Txn/Order slabs, ids, NONE
  src/resources.rs   # Servers (FIFO k-server), Pool, Gate
  src/locks.rs       # Row, RowLock
  src/truth.rs       # Ev/EvKind compact events, ring, Truth ledger, checks + witnesses
  src/metrics.rs     # Handles registered at init
  src/model.rs       # FlashSale: Model impl, buyers, LB, checkout, payment
  src/postgres.rs    # statement pipeline, isolation, strategy programs, commit/abort
  tests/common/mod.rs  tests/validate.rs  tests/strategies.rs  tests/isolation.rs
  tests/payment.rs  tests/buyers.rs  tests/checks.rs  tests/metrics.rs
  tests/presets.rs  tests/analytic.rs  tests/conformance.rs  tests/perf.rs
testdata/flashsale/presets/01-naive-rmw.json 02-select-for-update.json 03-optimistic-retry.json 04-conditional-update.json
testdata/flashsale/scenarios/alibaba-2012-mini.json  undersell-demo.json
testdata/goldens/flashsale-presets.json
testdata/conformance/flashsale.json
```

`model.rs` holds the request flow and `postgres.rs` holds the database semantics. If `model.rs` grows past about 600 lines, split it into `buyers.rs` and `checkout.rs` along the same `impl FlashSale` blocks.

---

### Task 0: P1 carry-overs: central request validation (R21), `Ctx::stream` doc (R20), version-free tests (R23)

These items are carried from P1 (see the ledger, "Carried from P1"). Nothing before Task 13 consumes them, so this task can run beside the sim chain (see the ledger's parallel groups).

**Files:**
- Modify:
  - `engine/core/src/engine.rs` (the `Ctx::stream` doc comment only)
  - `engine/registry/src/lib.rs` (`Build`, `create_runner`, the toy row, one test)
  - `sims/toy/model/src/lib.rs` (`build` signature) and `sims/toy/model/tests/analytic.rs` (`try_build`)
  - `packages/engine-wasm/test/determinism.test.ts`, `packages/engine-client/test/client.test.ts`
  - `CONTRIBUTING.md` (the "Determinism rules" and "Goldens and the engine version" sections)

**Interfaces:**
- Consumes: `EngineOptions::from_request` (engine-core, unchanged).
- Produces:
  - **Registry:** `type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>`. `create_runner` runs these steps in order:
    1. parse the request (error `"invalid request: {e}"`);
    2. `EngineOptions::from_request(&req)?`;
    3. find the sim's row (error `"unknown sim: {id}"`);
    4. `build(&req, opts)`.
  - **Sim build convention** (the toy here, flashsale in Task 6): `pub fn build(req: &RunRequest, opts: EngineOptions, engine_version: &str) -> Result<Engine<M>, String>`.
    - A sim's `build` never calls `EngineOptions::from_request`.
    - It still checks `engine` and its own `params`. The toy keeps its `sim` check.
  - **`Ctx::stream` doc comment**, replacing the current two lines:

```rust
/// A fresh copy of stream `key` from its start: the same sequence `rng(key)` yields, but with
/// separate state (drawing from one never advances the other). Entities that share a key draw
/// identical numbers, so give each entity its own key (e.g. `buyer/{id}`). For hot paths: an
/// entity takes its stream once (e.g. in `Model::init`) and owns it.
```

  - **JS tests:**
    - `GoldenCase` gains `engine_version: string`.
    - `toyCase` is the first golden case whose `request.sim` is `"toy.single-queue"`. If there is none, it throws `no toy.single-queue golden case`.

- [ ] **Step 1: Write the failing tests.**
  - `sims/toy/model/tests/analytic.rs`: `try_build` passes validated options. Import `EngineOptions` from `failcraft_engine_core`. `rejects_bad_requests` keeps every case; its `schema_version`, bucket and duration cases now reach `from_request` through `try_build`.

```rust
fn try_build(v: Value) -> Result<Engine<SingleQueue>, String> {
    let req: RunRequest = serde_json::from_value(v).map_err(|e| e.to_string())?;
    build(&req, EngineOptions::from_request(&req)?, "0.1.0")
}
```

  - `engine/registry/src/lib.rs`: a new test. It passes both before and after the change, because it pins the check while the check moves into the registry.

```rust
#[test]
fn options_are_validated_before_any_sim_builds() {
    let err = |s: &str| create_runner(s).err().unwrap();
    assert_eq!(err(&VALID.replacen('{', r#"{"options":{"bucket_ms":0},"#, 1)), "options.bucket_ms must be > 0");
    assert!(err(&VALID.replace(r#""schema_version":1"#, r#""schema_version":2"#)).starts_with("unsupported schema_version 2"));
}
```

  - Both JS test files:
    - add `toyCase`;
    - replace every `goldens[0]`, and the `valid`/`base` request taken from it, with `toyCase`;
    - change the version check to `expect(info.engine_version).toBe(toyCase.engine_version)`.

    The pin matters because Task 13's `flashsale-presets.json` sorts before the toy files. `goldens[0]` would then become a flashsale case, and `runaway sim finishes truncated` would spread toy params over it.
- [ ] **Step 2: Run** `cargo test -p failcraft-sim-toy`. Expected: FAIL to compile, because `build` takes 2 arguments and 3 are supplied.
- [ ] **Step 3: Implement.**
  - **Toy:** `build(req, opts, engine_version)`, without its own `EngineOptions::from_request` call. Doc: "Builds the engine from a request whose options the registry already validated (`EngineOptions::from_request`); every other failure is an `Err` message."
  - **Registry:**
    - the `Build` type;
    - `create_runner` as in Interfaces, with a doc comment that names the options check;
    - the toy row `|req, opts| Ok(Box::new(failcraft_sim_toy::build(req, opts, ENGINE_VERSION)?))`.
  - **`Ctx::stream`:** the doc comment from Interfaces. There is no code change; `stream_is_a_fresh_copy_of_the_named_stream` already pins the behaviour.
  - **`CONTRIBUTING.md`:**
    - In "Determinism rules", the first sentence requires "an identical `result_hash` and `output_hash`".
    - In "Goldens and the engine version", add: "Tests read the expected engine version from the goldens, so a version bump needs only `make goldens`."
- [ ] **Step 4: Verify.** Keep the commands scoped (no `make test` and no `--workspace`), so this task can run while the sim crate is mid-edit.
  - Run `cargo test -p failcraft-engine-core -p failcraft-registry -p failcraft-sim-toy -p failcraft-engine-wasm && cargo clippy -p failcraft-engine-core -p failcraft-registry -p failcraft-sim-toy -p failcraft-engine-wasm --all-targets -- -D warnings`. Expected:
    - PASS, with no warnings;
    - `golden_cases_match` passes with the toy hashes unchanged (`13688cdacbcc321f` / `a022745da7b4d9e9`).
  - Run `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client typecheck`. Expected: all exit 0.
  - Run `grep -rn '"0\.1\.0"' packages/engine-wasm/test packages/engine-client/test`. Expected: no output.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 1: FlashSale schema types

**Files:**
- Create: `schema/src/flashsale/{mod.rs,design.rs,scenario.rs,output.rs}`
- Modify: `schema/src/lib.rs` (add `pub mod flashsale;` and re-export the public types at the crate root)
- Test: inline `#[cfg(test)]` in `schema/src/flashsale/mod.rs`

**Interfaces:**
- Produces (all derive `Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq`; inputs add `#[serde(deny_unknown_fields)]`; enums use `rename_all = "snake_case"`). The field-less enums `LbAlgorithm`, `PerUserLimitCheck`, `Isolation`, `Role`, `CheckId`, `CheckStatus`, `AbortReason` and `RejectReason` also derive `Copy, Eq`, for two reasons:
  - Task 4 stores `AbortReason` and `RejectReason` in the `Copy` `EvKind`;
  - Task 10's tests copy `CheckId` and `CheckStatus` out of `&Check`.

  The types:
  - `pub struct Ident(String)`:
    - Custom `Deserialize` enforces `^[a-z][a-z0-9-]{0,31}$` with a hand-written byte check (no regex crate). The error is `identifier must match ^[a-z][a-z0-9-]{0,31}$, got "<s>"`.
    - A manual `JsonSchema` gives `{"type":"string","pattern":"^[a-z][a-z0-9-]{0,31}$"}`, following the `Seed` pattern.
    - Also `fn as_str(&self) -> &str` and `impl TryFrom<&str>`.
    - `pub type BoxId = Ident; pub type SkuId = Ident;`
  - `pub struct FlashSaleParams { pub design: Design, pub scenario: Scenario }`
  - `pub struct Design { pub boxes: Vec<BoxSpec>, pub links: Vec<Link> }`
  - `pub struct BoxSpec { pub id: BoxId, #[serde(flatten)] pub config: BoxConfig }`
  - `#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)] pub enum BoxConfig`, with variants:
    - `Buyers {}`
    - `LoadBalancer { algorithm: LbAlgorithm }`
    - `Checkout(CheckoutConfig)`
    - `Postgres(PostgresConfig)`
    - `Payment(PaymentConfig)`
  - `pub enum LbAlgorithm { RoundRobin, LeastConn, P2c }`
  - `pub struct CheckoutConfig { pub replicas: u32, pub threads_per_replica: u32, pub pool_size: u32, pub app_time: Dist, pub idempotency: bool, pub per_user_limit_check: PerUserLimitCheck, pub db_timeout_ms: u32, pub retry: RetryPolicy }`
  - `pub enum PerUserLimitCheck { None, Naive, UniqueConstraint }`
  - `pub struct PostgresConfig { pub isolation: Isolation, pub max_connections: u32, pub cpu_cores: u32, pub stmt_time: Dist, pub commit_time: Dist, pub strategy: StockStrategy }`
  - `pub enum Isolation { ReadCommitted, RepeatableRead, Serializable }`
  - `#[serde(tag = "kind")] pub enum StockStrategy { NaiveRmw, SelectForUpdate, Optimistic { max_retries: u32 }, ConditionalUpdate }`
  - `pub struct PaymentConfig { pub latency: Dist, pub fail_prob: f64, pub timeout_ms: u32 }`
  - `pub struct Link { pub from: BoxId, pub to: BoxId, pub role: Role }`
  - `pub enum Role { Http, StockStore, PaymentProvider }`
  - `pub struct RetryPolicy { pub max_attempts: u32, pub backoff: Backoff }`
  - `#[serde(tag = "kind")] pub enum Backoff { None, Fixed { ms: u32 }, Exponential { base_ms: u32, cap_ms: u32 }, FullJitter { base_ms: u32, cap_ms: u32 } }`
  - `pub struct Scenario { pub skus: Vec<Sku>, pub buyers: BuyersSpec, pub payment_window_ms: u32 }` (no `faults` field until P2c)
  - `pub struct Sku { pub id: SkuId, pub stock: u64, #[serde(default)] pub per_user_limit: Option<u32> }`
  - `pub struct BuyersSpec { pub count: u32, pub arrival: Arrival, pub double_click_prob: f64, pub double_click_delay: Dist, pub think_time: Dist, pub retry: RetryPolicy, pub timeout_ms: u32 }` (D3)
  - `#[serde(tag = "kind")] pub enum Arrival { Spike { window_ms: u32 }, Uniform { window_ms: u32 }, Waves { count: u32, window_ms: u32, gap_ms: u32 } }`
  - Output (no `deny_unknown_fields`):
    - `pub struct FlashSaleSummary { pub checks: Vec<Check>, pub witness_events: Vec<DomainEvent>, pub skus: Vec<SkuOutcome>, pub latency: HistSummary }`
    - `pub struct Check { pub id: CheckId, pub status: CheckStatus, pub value: f64, pub witnesses: Vec<Vec<u64>> }`
    - `pub enum CheckId { Oversold, Undersold, DuplicateOrders, PerUserLimit, PaymentOrderMatch, Fairness }`
    - `pub enum CheckStatus { Pass, Fail, Warn }`
    - `pub struct SkuOutcome { pub id: SkuId, pub initial: u64, pub confirmed: u64, pub true_remaining: i64, pub row_value: i64 }`
    - `pub struct DomainEvent { pub id: u64, pub t_ns: u64, #[serde(rename = "box")] pub box_id: BoxId, pub buyer: u32, pub attempt: u32, pub kind: DomainEventKind }`
    - `#[serde(tag = "type")] pub enum DomainEventKind`, with variants:
      - `Arrive`
      - `Read { sku: SkuId, value: i64 }`
      - `Write { sku: SkuId, value: i64 }`
      - `LockWait { sku: SkuId }`
      - `LockAcquire { sku: SkuId }`
      - `Commit`
      - `Abort { reason: AbortReason }`
      - `OrderCreated { order: u32 }`
      - `PaymentCaptured`
      - `PaymentFailed`
      - `Rejected { reason: RejectReason }`
      - `Restored { sku: SkuId, value: i64 }`
    - `pub enum AbortReason { SerializationFailure, Timeout, TooManyClients, UniqueViolation, OptimisticConflict, PaymentTimeout }`
    - `pub enum RejectReason { SoldOut, LimitExceeded, Error, ClientTimeout }`

- [ ] **Step 1: Write the failing tests** in `schema/src/flashsale/mod.rs`:

```rust
const PRESET_SHAPE: &str = r#"{"design":{"boxes":[
  {"id":"buyers","kind":"buyers"},
  {"id":"lb","kind":"load_balancer","algorithm":"round_robin"},
  {"id":"checkout","kind":"checkout","replicas":2,"threads_per_replica":8,"pool_size":10,
   "app_time":{"kind":"constant","ns":2000000},"idempotency":true,"per_user_limit_check":"unique_constraint",
   "db_timeout_ms":5000,"retry":{"max_attempts":3,"backoff":{"kind":"exponential","base_ms":50,"cap_ms":500}}},
  {"id":"pg","kind":"postgres","isolation":"read_committed","max_connections":100,"cpu_cores":4,
   "stmt_time":{"kind":"constant","ns":300000},"commit_time":{"kind":"constant","ns":1000000},
   "strategy":{"kind":"optimistic","max_retries":5}},
  {"id":"pay","kind":"payment","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,"timeout_ms":2000}],
 "links":[{"from":"buyers","to":"lb","role":"http"},{"from":"lb","to":"checkout","role":"http"},
  {"from":"checkout","to":"pg","role":"stock_store"},{"from":"checkout","to":"pay","role":"payment_provider"}]},
 "scenario":{"skus":[{"id":"sku-0","stock":500,"per_user_limit":1}],
  "buyers":{"count":2000,"arrival":{"kind":"spike","window_ms":2000},"double_click_prob":0.05,
   "double_click_delay":{"kind":"uniform","min_ns":50000000,"max_ns":300000000},
   "think_time":{"kind":"constant","ns":0},
   "retry":{"max_attempts":3,"backoff":{"kind":"full_jitter","base_ms":200,"cap_ms":2000}},"timeout_ms":10000},
  "payment_window_ms":900000}}"#;

#[test] fn params_round_trip_exactly() {
    let p: FlashSaleParams = serde_json::from_str(PRESET_SHAPE).unwrap();
    assert!(matches!(p.design.boxes[3].config, BoxConfig::Postgres(PostgresConfig { strategy: StockStrategy::Optimistic { max_retries: 5 }, .. })));
    let v: serde_json::Value = serde_json::from_str(PRESET_SHAPE).unwrap();
    assert_eq!(serde_json::to_value(&p).unwrap(), v);
}
#[test] fn ident_rules() {
    // the pattern allows 1 + 31 = 32 chars: the 32-char id is the longest valid one, 33 chars is too long
    for ok in ["a", "sku-0", "checkout-2", "a2345678901234567890123456789012"] { assert!(Ident::try_from(ok).is_ok(), "{ok}"); }
    for bad in ["", "0a", "A", "a_b", "a.b", "a23456789012345678901234567890123"] { assert!(Ident::try_from(bad).is_err(), "{bad}"); }
    let e = serde_json::from_str::<Ident>("\"Bad\"").unwrap_err().to_string();
    assert!(e.contains("^[a-z][a-z0-9-]{0,31}$"), "{e}");
}
#[test] fn unknown_fields_rejected_everywhere() {
    let base: serde_json::Value = serde_json::from_str(PRESET_SHAPE).unwrap();
    for ptr in ["", "/design", "/design/boxes/1", "/design/boxes/2", "/design/links/0", "/scenario", "/scenario/buyers", "/scenario/skus/0", "/design/boxes/3/strategy"] {
        let mut v = base.clone();
        v.pointer_mut(ptr).unwrap().as_object_mut().unwrap().insert("bogus".into(), 1.into());
        let e = serde_json::from_value::<FlashSaleParams>(v).unwrap_err().to_string();
        assert!(e.contains("bogus"), "{ptr}: {e}");
    }
}
#[test] fn domain_event_shape() {
    let e = DomainEvent { id: 7, t_ns: 9, box_id: Ident::try_from("pg").unwrap(), buyer: 3, attempt: 4,
        kind: DomainEventKind::Read { sku: Ident::try_from("sku-0").unwrap(), value: 1 } };
    assert_eq!(serde_json::to_value(&e).unwrap(), serde_json::json!(
        {"id":7,"t_ns":9,"box":"pg","buyer":3,"attempt":4,"kind":{"type":"read","sku":"sku-0","value":1}}));
}
#[test] fn check_shape() {
    let c = Check { id: CheckId::PaymentOrderMatch, status: CheckStatus::Warn, value: 0.5, witnesses: vec![vec![1, 2]] };
    assert_eq!(serde_json::to_value(&c).unwrap(), serde_json::json!(
        {"id":"payment_order_match","status":"warn","value":0.5,"witnesses":[[1,2]]}));
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-schema flashsale`. Expected: FAIL (types are not defined yet).
- [ ] **Step 3: Implement the types above.**
  - `serde` does not support `deny_unknown_fields` together with `flatten`. Put `deny_unknown_fields` on `BoxConfig` and its config structs, never on `BoxSpec`.
  - If the `/design/boxes/1` or `/design/boxes/2` cases still pass with the unknown field, use a fallback: hand-write `Deserialize for BoxSpec`. Read the object into a `serde_json::Map`, remove `id`, then deserialize `BoxConfig` from the rest. Keep the derived `JsonSchema`.
- [ ] **Step 4: Run** `cargo test -p failcraft-schema`. Expected: PASS, including the existing seed and run tests.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: JSON Schema export and TypeScript types

**Files:**
- Modify:
  - `schema/src/bin/export_schemas.rs` (add 2 entries)
  - `packages/schema-ts/scripts/gen.mjs` (`names` += `"flashsale-params"`, `"flashsale-summary"`)
  - `packages/schema-ts/src/index.ts`
  - `packages/schema-ts/test/types.test.ts`
- Create (generated): `schema/generated/flashsale-params.schema.json`, `schema/generated/flashsale-summary.schema.json`, regenerated `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Consumes: the Task 1 types.
- Produces:
  - `("flashsale-params.schema.json", render::<FlashSaleParams>())` and `("flashsale-summary.schema.json", render::<FlashSaleSummary>())`.
  - `@failcraft/schema-ts` additionally exports every flashsale type in `generated.ts` (the brief asks for TS types for every new type):
    - `FlashSaleParams`, `Design`, `BoxSpec`, `BoxConfig`, `LbAlgorithm`, `CheckoutConfig`, `PerUserLimitCheck`, `PostgresConfig`, `Isolation`, `StockStrategy`, `PaymentConfig`, `Link`, `Role`, `RetryPolicy`, `Backoff`;
    - `Scenario`, `Sku`, `BuyersSpec`, `Arrival`;
    - `FlashSaleSummary`, `Check`, `CheckId`, `CheckStatus`, `DomainEvent`, `DomainEventKind`, `AbortReason`, `RejectReason`, `SkuOutcome`, `Ident`.
    - If the generator does not emit one of these as a named type, drop it from the list and say so in the report.

- [ ] **Step 1: Write the failing test.** Add `FlashSaleParams, FlashSaleSummary` to the existing `import type { RunRequest, RunUpdate } from "../src/index";` line of `packages/schema-ts/test/types.test.ts`, then append:

```ts
test("flashsale params and summary types", () => {
  const strategy: FlashSaleParams["design"]["boxes"][number] = {
    id: "pg", kind: "postgres", isolation: "repeatable_read", max_connections: 100, cpu_cores: 4,
    stmt_time: { kind: "constant", ns: 1 }, commit_time: { kind: "constant", ns: 1 },
    strategy: { kind: "optimistic", max_retries: 3 } };
  expectTypeOf(strategy.id).toEqualTypeOf<string>();
  const s = {} as FlashSaleSummary;
  expectTypeOf(s.checks[0].status).toEqualTypeOf<"pass" | "fail" | "warn">();
  expectTypeOf(s.witness_events[0].box).toEqualTypeOf<string>();
});
```

- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: FAIL (the types are not exported).
- [ ] **Step 3: Implement.** Add the export entries, the `names` (and fix `gen.mjs`'s "Merge the five schemas" comment, which no longer counts right) and the `index.ts` exports. Then run `PATH=/opt/homebrew/bin:$PATH make schema`.
  - If `gen.mjs` throws `conflicting $defs.<X>` (e.g., `Dist`, `HistSummary`, `Seed`), make the colliding definitions byte-identical. Do not rename them.
  - If json-schema-to-typescript emits duplicate numbered types (`BoxConfig1`), extend the existing `stripRefDefaults` pass to the offending keyword. Note it in the report.
- [ ] **Step 4: Verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck && PATH=/opt/homebrew/bin:$PATH make schema-check`. Expected: all exit 0.
  - Run `grep -c pattern schema/generated/flashsale-params.schema.json`. Expected: ≥ 1, since `Ident` carries its pattern.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Sim crate, validation, role table and capability matrix

**Files:**
- Create:
  - `sims/flashsale/model/Cargo.toml` (edition, license and version inherited from the workspace, as in the toy). Deps:
    - path deps: `failcraft-engine-core`, `failcraft-schema`;
    - `serde_json.workspace = true`, `libm = "0.2"`;
    - `hdrhistogram = { version = "7.6", default-features = false }`.
    - No `rand_xoshiro`: use `failcraft_engine_core::{Xoshiro256PlusPlus, rand_core}`.
  - `sims/flashsale/model/src/{lib.rs,validate.rs}`
  - `sims/flashsale/model/tests/{common/mod.rs,validate.rs}`
- Modify:
  - root `Cargo.toml` (members += `"sims/flashsale/model"`). Add the member only after the crate's `Cargo.toml` exists.
  - `Cargo.lock`, which Step 2's plain `cargo test` writes.

**Interfaces:**
- Consumes: Task 1 types; `failcraft_schema::{RunRequest, EngineKind}`. Request options are not this crate's concern: the registry validates them (Task 0), and Task 6's `build` receives the result.
- Produces (`validate.rs`). The fields of `Topology`, `CheckoutTopo` and `LbTopo` are `pub`, and `Target` derives `Clone, Copy, Debug, PartialEq, Eq`, because the tests read them:
  - `pub struct Topology`:
    - `buyers: usize` (box index)
    - `checkouts: Vec<CheckoutTopo { box_ix: usize, cfg: CheckoutConfig, store: usize, payment: Option<usize> }>`
    - `stores: Vec<(usize, PostgresConfig)>`
    - `payments: Vec<(usize, PaymentConfig)>`
    - `lbs: Vec<LbTopo { box_ix: usize, algorithm: LbAlgorithm, targets: Vec<Target> }>`
    - `front: Target`
    - `box_ids: Vec<Ident>` (indexed by box index)
  - `pub enum Target { Lb(usize /*lbs index*/), Replica { checkout: usize, replica: u32 } }`. LB targets are flattened in link declaration order: a checkout contributes each replica, a nested LB contributes one target. If `front` is a checkout with several replicas, the model round-robins across them (D5 note).
  - `pub fn validate(p: &FlashSaleParams) -> Result<Topology, String>`
  - `const ROLE_TABLE: &[(Kind, Role, Kind)]`, where `Kind` is a private `enum Kind { Buyers, LoadBalancer, Checkout, Postgres, Payment }`.
    - The table stays crate-private like `Kind`. A `pub` table would leak the private type, which `private_interfaces` turns into an error under `-D warnings`.
    - Entries:
      - `(Buyers, Http, LoadBalancer)`, `(Buyers, Http, Checkout)`
      - `(LoadBalancer, Http, LoadBalancer)`, `(LoadBalancer, Http, Checkout)`
      - `(Checkout, StockStore, Postgres)`
      - `(Checkout, PaymentProvider, Payment)`
  - `pub struct Capability { kind: Kind, pub strategies: &'static [&'static str], pub isolations: &'static [Isolation] }` and `pub const CAPABILITIES: &[Capability]`.
    - Postgres lists all four strategy tags (`"naive_rmw","select_for_update","optimistic","conditional_update"`) and all three isolations.
    - P2b appends rows.
  - `lib.rs`: `pub const SIM_ID: &str = "flashsale";` and `pub fn parse_and_validate(req: &RunRequest) -> Result<(FlashSaleParams, Topology), String>`, which runs:
    1. `engine == Exact`, else `"engine must be \"exact\" for sim flashsale"`;
    2. a params parse with the prefix `"invalid params: "`;
    3. `validate`.
- Validation rules. Every error string starts with `"<box-id>: "` when a box is involved.

  | Rule | Error text |
  |---|---|
  | Unique box ids | `"<id>: duplicate box id"` |
  | Links reference existing boxes | `"link <from>-><to>: unknown box <x>"` |
  | Role compatibility | `"<from>: <role> link to <to> (<kind>) not allowed"` |
  | Exactly one `buyers` box | `"design: expected exactly one buyers box, found <n>"` |
  | `buyers` has exactly one outgoing `http` link | `"<buyers-id>: needs exactly one http link"` |
  | Every LB has ≥ 1 outgoing `http` link | `"<id>: needs at least one http target"` |
  | No cycles among http links (DFS with an explicit stack). This comes before the depth rule, because a cycle is a chain of unbounded length | `"<id>: http links form a cycle"` |
  | At most 4 LBs on any path from buyers to a checkout | `"<id>: more than 4 load balancers in a chain"` |
  | Every checkout is reachable from buyers via http | `"<id>: not reachable from buyers"` |
  | Every checkout has exactly one `stock_store` link | `"<id>: needs exactly one stock_store link"` |
  | Every checkout has at most one `payment_provider` link | — |
  | Strategy capability | `"<pg-id>: strategy <tag> not supported by postgres"` |
  | Isolation capability | `"<pg-id>: isolation <x> not supported by postgres"` |
  | Counts > 0: replicas, threads, pool, max_connections, cpu_cores, `retry.max_attempts`, `buyers.count`, `skus` non-empty, `db_timeout_ms`, `timeout_ms`, window_ms, waves.count | `"<id>: <field> must be > 0"`; scenario fields use `"scenario: ..."` |
  | Probabilities finite and in [0,1] | `"<id>: fail_prob must be in [0, 1]"`, `"scenario: buyers.double_click_prob must be in [0, 1]"` |
  | LogNormal sigma finite and ≥ 0 in every `Dist` | — |
  | `replicas × pool_size` (u64) ≤ 100_000 per checkout | `"<id>: replicas × pool_size must be ≤ 100000"` |
  | `buyers.count ≤ 5_000_000` | `"scenario: buyers.count must be ≤ 5000000"` |
  | `Exponential`/`FullJitter` need `base_ms ≤ cap_ms` | — |
  | `per_user_limit_check = unique_constraint` requires `per_user_limit == Some(1)` on every SKU | `"<checkout-id>: unique_constraint requires per_user_limit 1 on every sku"` |
  | SKU ids unique | — |
  | Every SKU `stock ≤ 2^53 − 1` | — |
  | P2a uses SKU 0 only (more SKUs are allowed and ignored by buyers) | — |

- [ ] **Step 1: Write the failing tests.**
  - `tests/common/mod.rs` gets the shared helpers below. All later test files use them.
    - It starts with `#![allow(dead_code)]`, because each test binary uses a different subset of the helpers and clippy runs with `-D warnings`.

```rust
pub fn request(design: Value, scenario: Value, seed: &str, duration_ms: u64) -> RunRequest;   // schema_version 1, sim "flashsale", engine exact, options {bucket_ms:100, max_events:50_000_000}
pub fn base_design() -> Value;          // the PRESET_SHAPE design from Task 1 (constant dists)
pub fn base_scenario() -> Value;        // the PRESET_SHAPE scenario
pub fn set(v: &mut Value, ptr: &str, x: Value);  // JSON-pointer set: replaces the value, or inserts the last key when its parent object exists; panics when the parent is missing
```

  `tests/validate.rs`:

```rust
type Mutation = Box<dyn Fn(&mut Value, &mut Value)>;   // alias keeps clippy::type_complexity quiet
#[test] fn accepts_base_design() { assert!(parse_and_validate(&request(base_design(), base_scenario(), "000000000000002a", 60_000)).is_ok()); }
#[test] fn rejects_invalid_designs() {
    // (mutation, expected substring). Each mutation applies to base_design()/base_scenario() via `set` or array edits.
    let cases: Vec<(&str, Mutation, &str)> = vec![
        ("dup id",        Box::new(|d, _| set(d, "/boxes/1/id", json!("buyers"))), "buyers: duplicate box id"),
        ("dangling",      Box::new(|d, _| set(d, "/links/0/to", json!("nope"))), "unknown box nope"),
        ("bad role",      Box::new(|d, _| set(d, "/links/2/role", json!("http"))), "checkout: http link to pg (postgres) not allowed"),
        ("two buyers",    Box::new(|d, _| d["boxes"].as_array_mut().unwrap().push(json!({"id":"b2","kind":"buyers"}))), "expected exactly one buyers box, found 2"),
        ("cycle",         Box::new(|d, _| { d["boxes"].as_array_mut().unwrap().push(json!({"id":"lb2","kind":"load_balancer","algorithm":"p2c"}));
                                             d["links"].as_array_mut().unwrap().extend([json!({"from":"lb","to":"lb2","role":"http"}), json!({"from":"lb2","to":"lb","role":"http"})]); }), "http links form a cycle"),
        ("unreachable",   Box::new(|d, _| { let mut co2 = d["boxes"][2].clone(); co2["id"] = json!("co2"); d["boxes"].as_array_mut().unwrap().push(co2);
                                             d["links"].as_array_mut().unwrap().push(json!({"from":"co2","to":"pg","role":"stock_store"})); }), "co2: not reachable from buyers"),
        ("lb depth",      Box::new(|d, _| { for i in 2..=5 { d["boxes"].as_array_mut().unwrap().push(json!({"id": format!("lb{i}"), "kind":"load_balancer","algorithm":"round_robin"})); }
                                             set(d, "/links/1/to", json!("lb2"));
                                             for (a, b) in [("lb2","lb3"),("lb3","lb4"),("lb4","lb5"),("lb5","checkout")] { d["links"].as_array_mut().unwrap().push(json!({"from":a,"to":b,"role":"http"})); } }),
                          "more than 4 load balancers in a chain"),
        ("lb no target",  Box::new(|d, _| { d["links"].as_array_mut().unwrap().remove(1); }), "lb: needs at least one http target"),
        ("no store",      Box::new(|d, _| { d["links"].as_array_mut().unwrap().remove(2); }), "checkout: needs exactly one stock_store link"),
        ("zero replicas", Box::new(|d, _| set(d, "/boxes/2/replicas", json!(0))), "checkout: replicas must be > 0"),
        ("fail_prob",     Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(1.5))), "pay: fail_prob must be in [0, 1]"),
        ("pool cap",      Box::new(|d, _| { set(d, "/boxes/2/replicas", json!(1001)); set(d, "/boxes/2/pool_size", json!(100)); }), "100000"),
        ("dc prob",       Box::new(|_, s| set(s, "/buyers/double_click_prob", json!(-0.1))), "scenario: buyers.double_click_prob must be in [0, 1]"),
        ("unique needs 1",Box::new(|_, s| set(s, "/skus/0/per_user_limit", json!(2))), "checkout: unique_constraint requires per_user_limit 1 on every sku"),
        ("bad box id",    Box::new(|d, _| set(d, "/boxes/1/id", json!("LB"))), "invalid params"),
        ("unknown field", Box::new(|d, _| set(d, "/boxes/1/weight", json!(1))), "weight"),
        ("engine flow",   Box::new(|_, _| {}), "engine must be \"exact\""),   // request built with engine "flow"
    ];
    for (name, f, needle) in cases {
        let (mut d, mut s) = (base_design(), base_scenario()); f(&mut d, &mut s);
        let mut req = request(d, s, "000000000000002a", 60_000);
        if name == "engine flow" { req.engine = EngineKind::Flow; }
        let err = parse_and_validate(&req).err().unwrap_or_else(|| panic!("{name}: expected Err"));
        assert!(err.contains(needle), "{name}: {err:?} should contain {needle:?}");
    }
}
#[test] fn capability_matrix_lists_postgres_everything() {
    let pg = CAPABILITIES.iter().find(|c| c.kind_name() == "postgres").unwrap();
    assert_eq!(pg.strategies, ["naive_rmw", "select_for_update", "optimistic", "conditional_update"]);
    assert_eq!(pg.isolations.len(), 3);
}
#[test] fn buyer_cap_boundary() {
    let mut s = base_scenario(); set(&mut s, "/buyers/count", json!(5_000_000));
    assert!(parse_and_validate(&request(base_design(), s.clone(), "000000000000002a", 60_000)).is_ok());
    set(&mut s, "/buyers/count", json!(5_000_001));
    assert!(parse_and_validate(&request(base_design(), s, "000000000000002a", 60_000)).unwrap_err().contains("5000000"));
}
#[test] fn lb_targets_flatten_replicas_in_link_order() {
    let t = parse_and_validate(&request(base_design(), base_scenario(), "000000000000002a", 1)).unwrap().1;
    assert_eq!(t.lbs[0].targets, vec![Target::Replica { checkout: 0, replica: 0 }, Target::Replica { checkout: 0, replica: 1 }]);
    assert_eq!(t.front, Target::Lb(0));
}
```

  `Capability::kind_name(&self) -> &'static str` is a small helper so tests avoid the private `Kind`.

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test validate`. Expected: FAIL (the crate does not compile yet).
- [ ] **Step 3: Implement** `validate.rs` and `lib.rs` as specified.
  - Keep `ROLE_TABLE` and `CAPABILITIES` as plain `const` data.
  - Look up the strategy tag with a `fn strategy_tag(&StockStrategy) -> &'static str`.
  - Check rules in the table's order, so the first error is stable.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale --test validate && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS, no warnings.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Entities, compact events and FIFO resources

**Files:**
- Create: `sims/flashsale/model/src/{entities.rs,resources.rs}` (unit tests inline)
- Modify: `sims/flashsale/model/src/lib.rs` (`mod entities; mod resources;`)

**Interfaces:**
- Produces (`entities.rs`):
  - `pub const NONE: u32 = u32::MAX;`
  - `pub struct Slab<T> { items: Vec<T>, free: Vec<u32> }` with:
    - `with_capacity(n)`
    - `insert(T) -> u32`, which reuses freed ids
    - `get(u32) -> &T`, `get_mut(u32) -> &mut T`
    - `remove(u32)`
    - `len_live() -> usize`
    - Txns use a `Slab`. Attempts and orders are append-only `Vec`s reserved at init: `buyers × (retry.max_attempts + 1)`.
  - `#[derive(Clone, Copy)] pub struct Ev { pub id: u64, pub t_ns: u64, pub box_ix: u16, pub buyer: u32, pub attempt: u32, pub kind: EvKind }`
  - `#[derive(Clone, Copy)] pub struct Snapshot { pub seq: u64, pub value: i64, pub version: u64, pub truth: i64 }`. It is defined here, not in Task 5, because `Txn` below holds it; Task 5 uses it.
  - `#[derive(Clone, Copy)] pub enum EvKind` mirrors `DomainEventKind`, with `sku: u16` and the schema's `AbortReason`/`RejectReason` (those are `Copy`). Variants:
    - `Arrive`
    - `Read { sku, value: i64 }`
    - `Write { sku, value }`
    - `LockWait { sku }`
    - `LockAcquire { sku }`
    - `Commit`
    - `Abort(AbortReason)`
    - `OrderCreated(u32)`
    - `PaymentCaptured`
    - `PaymentFailed`
    - `Rejected(RejectReason)`
    - `Restored { sku, value }`
  - `pub enum Outcome { Ok, SoldOut, PaymentFailed, LimitExceeded, Error }` (`Copy`)
  - Entity structs. Fields are listed where later tasks depend on them; the implementer adds private bookkeeping:
    - The field names are fixed here. Fields that Tasks 7–10 first read raise `dead_code` until then, so Tasks 6–10 run clippy with `-A dead_code` (Task 6, Step 4) and Task 11 runs it strictly.
    - `Buyer { rank: u32, stream: Xoshiro256PlusPlus /* failcraft_engine_core */, double_click: bool, dc_delay_ns: u64, tries: u32, primary: u32, done: bool, first_order: u32 /* intrusive list via Order.next_for_buyer */, idem: Idem }`
    - `enum Idem { Free, InFlight { owner: u32, waiters: u32 /* intrusive list via Attempt.next_waiter */ }, Done(Outcome) }`
    - `Attempt { buyer: u32, try_no: u32, double_click: bool, sent_ns: u64, replica: u32, lb_path: [u16; 4], txn: u32, order: u32, gen: u32, db_tries: u32, opt_tries: u32, client_done: bool, next_waiter: u32 }`
    - `lb_path` holds up to 4 LB hops for least-conn bookkeeping. Validation (Task 3) rejects deeper chains.
    - `Txn { attempt: u32, kind: TxnKind /* Purchase | Confirm | Restore */, step: u8, seq: u32, view: Snapshot, snapshot: Option<Snapshot>, holds_lock: bool, read: Option<(i64, u64, Ev)>, write: Option<(i64 /*value*/, u64 /*read_version*/, Ev)>, observed_truth: i64, order: u32, submitted_ns: u64, in_service: bool }`
    - `Order { buyer: u32, key: u32, sku: u16, status: OrderStatus, needs_payment: bool, commit_seq: u64, created_ev: Ev, capture_ev: Option<Ev>, captures: u8, next_for_buyer: u32 }`
    - `enum OrderStatus { Uncommitted, Pending, Confirmed, Cancelled, Aborted }`
- Produces (`resources.rs`):
  - `pub struct Servers { cap: u32, busy: u32, queue: VecDeque<u32> }` with:
    - `new(cap, reserve)`
    - `acquire(&mut self, who: u32) -> bool`: true means granted now; otherwise the caller is queued FIFO.
    - `release(&mut self) -> Option<u32>`: hands the server straight to the next waiter (returned, `busy` unchanged), or frees it.
    - `remove(&mut self, who: u32) -> bool`
    - `busy() -> u32`, `queued() -> usize`
    - Used for checkout threads (one per replica) and Postgres CPU cores.
    - *Ponytail:* `remove` is O(queue). Timeouts are rare; use an indexed queue if profiling says so.
  - `pub struct Gate { max: u32, open: u32 }` with `new(max) -> Gate`, `try_open(&mut self) -> bool` and `open() -> u32`. `model.rs` needs `new` because the fields are private.
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum PoolGrant { Granted, Queued, TooManyClients }`. The tests compare it with `assert_eq!`.
  - `pub struct Pool { size: u32, opened: u32, idle: u32, waiters: VecDeque<u32> }` with:
    - `new(size, reserve)`
    - `acquire(&mut self, who, gate: &mut Gate) -> PoolGrant`. Rule: an idle connection gives `Granted`. Else, if `opened < size`, it is `Granted` if `gate.try_open()` succeeds (`opened += 1`), otherwise `TooManyClients`. Else (full) `Queued`.
    - `release(&mut self) -> Option<u32>`: handoff to the next waiter, else `idle += 1`.
    - `remove(&mut self, who) -> bool`
    - `in_use() -> u32`

- [ ] **Step 1: Write the failing tests** (inline):

```rust
#[test] fn servers_fifo_handoff() {
    let mut s = Servers::new(2, 8);
    assert!(s.acquire(1) && s.acquire(2) && !s.acquire(3) && !s.acquire(4));
    assert_eq!((s.busy(), s.queued()), (2, 2));
    assert_eq!(s.release(), Some(3));            // FIFO: 3 before 4, busy stays 2
    assert!(s.remove(4)); assert!(!s.remove(4));
    assert_eq!(s.release(), None); assert_eq!(s.release(), None);
    assert_eq!(s.busy(), 0);
}
#[test] fn pool_opens_lazily_through_gate() {
    let mut gate = Gate { max: 3, open: 0 };
    let (mut a, mut b) = (Pool::new(2, 4), Pool::new(2, 4));
    assert_eq!(a.acquire(1, &mut gate), PoolGrant::Granted);
    assert_eq!(a.acquire(2, &mut gate), PoolGrant::Granted);
    assert_eq!(a.acquire(3, &mut gate), PoolGrant::Queued);       // pool full, never TooManyClients
    assert_eq!(b.acquire(4, &mut gate), PoolGrant::Granted);
    assert_eq!(b.acquire(5, &mut gate), PoolGrant::TooManyClients); // gate full (3/3)
    assert_eq!(a.release(), Some(3));
    assert_eq!(b.release(), None);
    assert_eq!(b.acquire(6, &mut gate), PoolGrant::Granted);       // reuses the idle connection
    assert_eq!(gate.open(), 3);
}
#[test] fn slab_reuses_ids() {
    let mut s: Slab<u8> = Slab::with_capacity(4);
    let (a, b) = (s.insert(1), s.insert(2)); s.remove(a);
    assert_eq!(s.insert(3), a); assert_eq!(*s.get(b), 2); assert_eq!(s.len_live(), 2);
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --lib`. Expected: FAIL (not defined).
- [ ] **Step 3: Implement** the types with the signatures above.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale --lib`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Row lock manager, versions and lost-update detection

**Files:**
- Create: `sims/flashsale/model/src/locks.rs` (unit tests inline)
- Modify: `sims/flashsale/model/src/lib.rs` (`mod locks;`)

**Interfaces:**
- Consumes: `Ev`, `EvKind` and `Snapshot` (Task 4, `crate::entities`).
- Produces:
  - `pub struct Row { pub value: i64, pub version: u64, pub last_commit_seq: u64, pub last_read: Option<Ev>, pub last_write: Option<Ev> }`
  - `pub struct RowLock { holder: u32, queue: VecDeque<u32> }` with:
    - `new(reserve)`
    - `request(&mut self, txn: u32) -> bool` (granted now?)
    - `release(&mut self, txn: u32) -> Option<u32>` (next holder, granted in FIFO order)
    - `cancel(&mut self, txn: u32) -> bool` (drops a waiter)
    - `holder() -> Option<u32>`, `waiters() -> usize`
    - Releasing a lock that `txn` does not hold is a `debug_assert!` and a no-op.
  - `pub fn rr_conflict(snapshot: &Snapshot, row: &Row) -> bool` → `row.version != snapshot.version`
  - `pub enum Applied { Clean, LostUpdate { overwritten: [Option<Ev>; 2] /* [last_read, last_write] of the overwritten writer */ } }`
  - `pub fn apply_write(row: &mut Row, value: i64, read_version: u64, commit_seq: u64, read_ev: Option<Ev>, write_ev: Option<Ev>) -> Applied`. The lost-update rule:

```rust
let lost = row.version != read_version;           // this write was computed from a version it did not read
let overwritten = [row.last_read, row.last_write];
row.value = value; row.version += 1; row.last_commit_seq = commit_seq;
row.last_read = read_ev; row.last_write = write_ev;
if lost { Applied::LostUpdate { overwritten } } else { Applied::Clean }
```

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn lock_is_fifo_and_cancellable() {
    let mut l = RowLock::new(4);
    assert!(l.request(1)); assert!(!l.request(2)); assert!(!l.request(3));
    assert!(l.cancel(2));
    assert_eq!(l.release(1), Some(3)); assert_eq!(l.holder(), Some(3));
    assert_eq!(l.release(3), None); assert_eq!(l.holder(), None);
}
#[test] fn stale_write_is_a_lost_update_with_previous_writer_events() {
    let ev = |id| Some(Ev { id, t_ns: id, box_ix: 0, buyer: 0, attempt: 0, kind: EvKind::Commit });
    let mut r = Row { value: 1, version: 0, last_commit_seq: 0, last_read: None, last_write: None };
    assert!(matches!(apply_write(&mut r, 0, 0, 1, ev(1), ev(3)), Applied::Clean));      // A read v0, wrote
    match apply_write(&mut r, 0, 0, 2, ev(2), ev(4)) {                                   // B also read v0
        Applied::LostUpdate { overwritten } => assert_eq!(overwritten.map(|e| e.unwrap().id), [1, 3]),
        Applied::Clean => panic!("expected lost update"),
    }
    assert_eq!((r.value, r.version, r.last_commit_seq), (0, 2, 2));
}
#[test] fn rr_conflict_compares_versions() {
    let row = Row { value: 5, version: 3, last_commit_seq: 9, last_read: None, last_write: None };
    assert!(!rr_conflict(&Snapshot { seq: 9, value: 5, version: 3, truth: 5 }, &row));
    assert!(rr_conflict(&Snapshot { seq: 8, value: 6, version: 2, truth: 6 }, &row));
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --lib locks`. Expected: FAIL.
- [ ] **Step 3: Implement** `locks.rs`.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale --lib`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Model core and strategies 1–4 under READ COMMITTED

**Files:**
- Create: `sims/flashsale/model/src/{model.rs,postgres.rs}`, `sims/flashsale/model/tests/strategies.rs`
- Modify:
  - `sims/flashsale/model/src/lib.rs`: `mod model; mod postgres;`, `pub fn build`, `pub use model::{FlashSale, Event, StockView, OutcomeCounts, backoff_ns}`
  - `sims/flashsale/model/tests/common/mod.rs`: `try_build`, `run`, `tiny`, `scenario`

**Interfaces:**
- Consumes:
  - Tasks 3–5;
  - from `failcraft_engine_core`: `Model`, `Ctx`, `Engine`, `EngineOptions`, `SampleNs`, `SimTime`, `unit_f64`, `splitmix64`, `Xoshiro256PlusPlus`, `rand_core::Rng`;
  - the Task 0 build convention.
- Produces:
  - `pub fn build(req: &RunRequest, opts: EngineOptions, engine_version: &str) -> Result<Engine<FlashSale>, String>` = `parse_and_validate` + `FlashSale::new(topo, params)` + `Engine::new(model, req.seed, SIM_ID, engine_version, opts)`.
    - `opts` arrives already validated: the registry calls `EngineOptions::from_request` (Task 0).
  - `#[derive(Clone, Copy, Debug)] pub enum Event`, with variants:
    - `NextArrival`
    - `Send { attempt: u32 }`
    - `ClientTimeout { attempt: u32 }`
    - `AppDone { attempt: u32, gen: u32 }`
    - `StmtDone { txn: u32, seq: u32 }`
    - `WaitTimeout { txn: u32, seq: u32 }`
    - `PoolTimeout { attempt: u32, gen: u32 }`
    - `Backoff { attempt: u32, gen: u32 }`
    - `ClientRetry { buyer: u32 }`
    - `PaymentDone { attempt: u32 }`
    - `PaymentDeadline { attempt: u32 }`
    - `LateCapture { order: u32 }`

    This is the complete set. Task 6 handles the variants it needs; Tasks 7–9 fill in the rest.
  - `impl Traceable for Event`: `splitmix64((kind_index as u64) << 56 ^ (id as u64) << 24 ^ (second as u64))`.
    - `kind_index` is the variant's position (0–11).
    - `id` is the entity id (attempt, txn, buyer or order); `NextArrival` uses the arrival cursor.
    - `second` is `seq` or `gen`, else 0.
    - Swapping which entity wins therefore changes the hash, per the P1 `Traceable` rule.
  - `pub struct FlashSale` implementing `Model` with `type Event = Event`.
    - `fn new(topo: Topology, p: FlashSaleParams) -> FlashSale` only stores config and reserves slabs.
    - `init` does the following:
      1. Create each box's streams with `ctx.stream`:
         - `box/{id}/lb` (p2c draws)
         - `box/{id}/app`
         - `box/{id}/retry`
         - `box/{id}/db` (stmt and commit samples)
         - `box/{id}/pay`
      2. Create buyers and draw arrivals (D1) and behaviour (D2).
         - Keys are per entity (R20): `buyer/{i}` for each buyer, `box/{id}/…` for each box.
         - Never let two entities share a key, because `ctx.stream(key)` restarts the same sequence on every call.
      3. Build `arrivals: Vec<(u64 first_send_ns, u32 buyer)>`, sort it, and assign ranks.
      4. Register metric handles (Task 11).
      5. Schedule `NextArrival` at `arrivals[0].0`.
    - `NextArrival` handling: create attempt 1 for that buyer, send it, and reschedule `NextArrival` at the next entry.
  - Test accessors on `FlashSale`:
    - `pub fn stock_view(&self, sku: usize) -> StockView` → `StockView { row_value: i64, version: u64, orders_created: u64, confirmed: u64, true_remaining: i64, lost_updates: u64 }`
    - `pub fn outcome_counts(&self) -> OutcomeCounts` → `OutcomeCounts { ok, sold_out, payment_failed, limit_exceeded, error, client_timeout, serialization_failures, db_timeouts, too_many_clients, unique_violations, optimistic_conflicts, checkout_retries, buyer_retries, lock_waits, unresolved_attempts }`, all `u64`. These are client-side per-attempt outcomes plus DB counters. Task 11 mirrors them into metrics.
    - `pub fn arrival_order(&self) -> &[(u64, u32)]`
    - `pub fn replica_requests(&self) -> Vec<u64>`, indexed by global replica in topology order.
  - `pub fn backoff_ns(b: &Backoff, retry_no: u32 /* 1-based */, rng: &mut impl rand_core::Rng) -> u64`:
    - `None` → 0
    - `Fixed{ms}` → ms × 10^6
    - `Exponential{base_ms, cap_ms}` → `min(cap, base · 2^(retry_no−1))` ms, with saturating shifts
    - `FullJitter` → `next_u64() % (bound_ns + 1)` over that same bound in ns
    - Checkout retries draw from `box/{id}/retry`. Buyer retries (Task 9) draw from the buyer's stream.
  - `sim_summary` returns `serde_json::Value::Null` until Task 10.
  - `fn emit(&mut self, t_ns: u64, box_ix: u16, buyer: u32, attempt: u32, kind: EvKind) -> Ev` on `FlashSale` gives each domain event the next id from a `u64` counter. The pipeline's `emit X` lines call it.
    - Task 10 moves the counter into `Truth::emit` (same signature) and wires in `truth.lost_update` and `truth.sold_out`.
    - Until then, only the plain counters change (`lost_updates`, `sold_out`). `Truth` does not exist before Task 10.
  - `tests/common/mod.rs` gains:

```rust
/// What the registry does (Task 0): validate the options, then build.
pub fn try_build(req: &RunRequest) -> Result<Engine<FlashSale>, String> { build(req, EngineOptions::from_request(req)?, env!("CARGO_PKG_VERSION")) }
pub struct Run { pub engine: Engine<FlashSale>, pub summary: RunSummary, pub counters: BTreeMap<String, u64>, pub buckets: Vec<BucketSnapshot> }
pub fn run(req: &RunRequest) -> Run;   // try_build(req).unwrap() → step(100_000) until Finished, collecting take_buckets(); counters summed over buckets
/// buyers → checkout (no LB, no payment): replicas 1, threads 4, pool 4, app constant 2 ms, idempotency false,
/// per_user_limit_check "none", db_timeout_ms 5000, retry {1, none}; pg: cpu 4, max_connections 100,
/// stmt constant 300 µs, commit constant 1 ms, the given strategy/isolation.
pub fn tiny(strategy: Value, isolation: &str) -> Value;
/// skus [{id "sku-0", stock, per_user_limit null}], buyers {count, uniform{window_ms}, dc 0, dc_delay constant 0,
/// think constant 0, retry {1, none}, timeout_ms 10000}, payment_window_ms 900000.
pub fn scenario(count: u32, stock: u64, window_ms: u32) -> Value;
```

- **Statement pipeline** (`postgres.rs`). This is the algorithm the tests don't fully determine. RC only here; Task 7 adds the `[RR]` lines.

```text
submit(txn, stmt):                                   // the attempt's checkout thread issues a statement at `now`
  txn.seq += 1; txn.submitted_ns = now
  txn.view = Snapshot { seq: commit_seq, value: row.value, version: row.version, truth: true_remaining }  // RC statement snapshot
  [RR] if iso != ReadCommitted { txn.view = *txn.snapshot.get_or_insert(txn.view) }                   // txn snapshot = first statement
  if stmt.locks_row() && !txn.holds_lock {
      if lock.request(txn) { on_lock(txn) } else { emit LockWait; arm_wait_timeout(txn) /* Task 7 */ }
  } else { to_cpu(txn) }
on_lock(txn):                                        // granted at submit, or handed over by release()
  txn.holds_lock = true; lock_waits += (now > txn.submitted_ns); emit LockAcquire
  [RR] if iso != ReadCommitted && rr_conflict(&txn.snapshot.unwrap(), &row) { abort(txn, SerializationFailure); return }
  to_cpu(txn)
to_cpu(txn): if cpu.acquire(txn) { start_service(txn) } else if stmt != Commit { arm_wait_timeout(txn) /* Task 7 */ }
start_service(txn): txn.in_service = true; schedule StmtDone{txn, seq} after (stmt == Commit ? commit_time : stmt_time).sample(db stream)
on StmtDone{txn, seq}: if stale(seq) return; if let Some(next) = cpu.release() { start_service(next) }; apply(txn)
apply(txn) by stmt:
  CountUserOrders   -> Task 9
  Read              -> (v, ver) = (view.value, view.version); txn.read = (v, ver, emit Read{v}); txn.observed_truth = view.truth
  ReadForUpdate     -> (v, ver) = (row.value, row.version);   txn.read = ...;            txn.observed_truth = true_remaining
  UpdateLiteral(x)  -> txn.write = (x, txn.read.ver, emit Write{x})
  UpdateIfVersion(x, ver) -> if row.version != ver { lock.release(txn)→hand over; emit Abort{OptimisticConflict}; optimistic_rerun() }
                             else { txn.write = (x, ver, emit Write{x}) }
  UpdateDecrementIf -> v = row.value; txn.read = (v, row.version, emit Read{v}); txn.observed_truth = true_remaining;
                       if v >= 1 { txn.write = (v-1, row.version, emit Write{v-1}) } else { lock.release(txn)→hand over; outcome = SoldOut }
  UpdateIncrement   -> txn.write = (row.value+1, row.version, emit Write{row.value+1})
  InsertOrder       -> [Task 9 unique check]; push Order{status: Uncommitted, needs_payment: checkout has payment link}; emit OrderCreated (box = checkout)
  SetOrderStatus(s) -> remember s
  Commit            -> commit(txn)
  then advance the program (next step, App, or end)
commit(txn):
  commit_seq += 1
  if let Some((x, rv, wev)) = txn.write {
      if let Applied::LostUpdate { overwritten } = apply_write(&mut row, x, rv, commit_seq, read_ev, Some(wev)) {
          lost_updates += 1   // Task 10 adds truth.lost_update([overwritten[0], read_ev, overwritten[1], Some(wev)]): read_A, read_B, write_A, write_B
      }
  }
  Purchase with order: order.commit_seq = commit_seq; order.status = if needs_payment {Pending} else {Confirmed; confirmed += 1}; true_remaining -= 1
  Restore: order.status = Cancelled; true_remaining += 1; emit Restored{row.value}      (Task 8)
  Confirm: order.status = Confirmed; confirmed += 1                                       (Task 8)
  emit Commit; if txn.holds_lock { if let Some(n) = lock.release(txn) { on_lock(n) } }; release connection; continue attempt flow
abort(txn, reason):                                  // Task 7 callers; here only the optimistic path uses its tail
  txn.seq += 1 (stale StmtDone/WaitTimeout ignored); lock.cancel(txn) or release→hand over; cpu.remove(txn) unless in_service;
  inserted order -> Aborted; emit Abort{reason}; free txn; release connection
```

- **Transaction programs.** Steps run in order; `App` samples `app_time` on the checkout thread. `[Count]` exists only when `per_user_limit_check = naive` (Task 9). "→ SoldOut" means: issue `Commit`, then the outcome is `SoldOut`.

  | Strategy | Purchase | Restore (Task 8) |
  |---|---|---|
  | `naive_rmw` | [Count] `Read`, `App`, v>0 ? `UpdateLiteral(v−1)` : →SoldOut, `InsertOrder`, `Commit` | `Read`, `App`, `UpdateLiteral(v+1)`, `SetOrderStatus(Cancelled)`, `Commit` |
  | `select_for_update` | [Count] `ReadForUpdate`, `App`, v>0 ? `UpdateLiteral(v−1)` : →SoldOut, `InsertOrder`, `Commit` | `ReadForUpdate`, `App`, `UpdateLiteral(v+1)`, `SetOrderStatus(Cancelled)`, `Commit` |
  | `optimistic` | [Count] `Read`, `App`, v>0 ? `UpdateIfVersion(v−1, ver)` : →SoldOut, `InsertOrder`, `Commit` | `Read`, `App`, `UpdateIfVersion(v+1, ver)` (conflict → re-run, uncapped), `SetOrderStatus(Cancelled)`, `Commit` |
  | `conditional_update` | [Count] `App`, `UpdateDecrementIf` (0 rows →SoldOut), `InsertOrder`, `Commit` | `UpdateIncrement`, `SetOrderStatus(Cancelled)`, `Commit` |

  - **Confirm (Task 8):** `SetOrderStatus(Confirmed)`, `Commit`.
  - **Lock-taking statements:** `ReadForUpdate`, `UpdateLiteral`, `UpdateIfVersion`, `UpdateDecrementIf`, `UpdateIncrement`. Locks are held until `Commit`, or released at once on a 0-row result.
  - **Optimistic conflict:** re-run the purchase transaction after `backoff_ns(checkout.retry.backoff, opt_tries)`. Count `optimistic_conflicts` and `checkout_retries`. After `max_retries` re-runs the outcome is `Error`.
- **Flow wiring** (`model.rs`, D5):
  1. **`Send`:** route through `front` (the LB algorithms below), then `threads[replica].acquire`.
  2. **Thread granted:** run the idempotency hook (Task 9; pass-through now), then `pool.acquire`. On `Granted`, start the purchase transaction.
  3. **End of transaction:** release the connection. The next step is payment (Task 8), or respond.
  4. **Respond:** release the thread; if a waiter is next, it starts at step 2. The client side records the outcome when `!client_done`.

  LB algorithms:
  - `round_robin` keeps a per-LB counter mod targets.
  - `least_conn` picks the minimum in-flight, ties going to the lowest index.
  - `p2c` makes two `next_u64() % n` draws (with replacement) from the LB stream and keeps the lower in-flight, ties going to the lower index. It skips the draws when `n == 1`.
  - In-flight counts increment on forward and decrement on response.
  - A checkout used as `front` with several replicas uses its own round-robin counter.

- [ ] **Step 1: Write the failing tests** `tests/strategies.rs`. Constant service times make every outcome seed-independent.

```rust
fn go(strategy: Value, stock: u64) -> Run { run(&request(tiny(strategy, "read_committed"), scenario(2, stock, 1), "000000000000002a", 60_000)) }
#[test] fn naive_rc_two_concurrent_buyers_lose_an_update() {
    let r = go(json!({"kind":"naive_rmw"}), 1); let s = r.engine.model().stock_view(0);
    assert_eq!((s.confirmed, s.row_value, s.true_remaining, s.lost_updates), (2, 0, -1, 1));
}
#[test] fn select_for_update_serializes() {
    let r = go(json!({"kind":"select_for_update"}), 1); let (s, o) = (r.engine.model().stock_view(0), r.engine.model().outcome_counts());
    assert_eq!((s.confirmed, s.lost_updates, o.ok, o.sold_out), (1, 0, 1, 1)); assert!(o.lock_waits >= 1);
}
#[test] fn optimistic_conflict_reruns() {
    let r = go(json!({"kind":"optimistic","max_retries":3}), 2); let (s, o) = (r.engine.model().stock_view(0), r.engine.model().outcome_counts());
    assert_eq!((s.confirmed, s.row_value, o.optimistic_conflicts, s.lost_updates), (2, 0, 1, 0));
    let r = go(json!({"kind":"optimistic","max_retries":3}), 1); let o = r.engine.model().outcome_counts();
    assert_eq!((o.ok, o.sold_out, o.optimistic_conflicts), (1, 1, 1));
}
#[test] fn conditional_update_rc_rechecks_after_wait() {
    let o = go(json!({"kind":"conditional_update"}), 1).engine.model().outcome_counts();
    assert_eq!((o.ok, o.sold_out, o.serialization_failures), (1, 1, 0));
    assert_eq!(go(json!({"kind":"conditional_update"}), 2).engine.model().stock_view(0).confirmed, 2);
}
#[test] fn arrivals_are_design_independent_and_spike_shaped() {
    let mut sc = scenario(10_000, 500, 2000); set(&mut sc, "/buyers/arrival", json!({"kind":"spike","window_ms":2000}));
    let a = try_build(&request(tiny(json!({"kind":"naive_rmw"}), "read_committed"), sc.clone(), "00000000000000aa", 1)).unwrap();
    let b = try_build(&request(tiny(json!({"kind":"conditional_update"}), "repeatable_read"), sc, "00000000000000aa", 1)).unwrap();
    assert_eq!(a.model().arrival_order(), b.model().arrival_order());
    let order = a.model().arrival_order();
    assert!(order.windows(2).all(|w| w[0] < w[1]));
    let first_half = order.iter().filter(|(t, _)| *t < 1_000_000_000).count() as f64 / 10_000.0;
    assert!((first_half - 0.75).abs() < 0.02, "{first_half}");          // triangular spike: F(W/2) = 0.75
}
#[test] fn lb_algorithms_distribute() {
    for (alg, check) in [("round_robin", 0u8), ("least_conn", 1), ("p2c", 2)] {
        let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/replicas", json!(2));          // tiny(): boxes = [buyers, checkout, pg]
        d["boxes"].as_array_mut().unwrap().insert(1, json!({"id":"lb","kind":"load_balancer","algorithm":alg}));
        set(&mut d, "/links/0/to", json!("lb"));
        d["links"].as_array_mut().unwrap().push(json!({"from":"lb","to":"checkout","role":"http"}));
        let per = run(&request(d, scenario(100, 1000, 1000), "000000000000002a", 60_000)).engine.model().replica_requests();
        match check { 0 => assert_eq!(per, vec![50, 50]), _ => assert!(per.iter().all(|&n| n > 0) && per.iter().sum::<u64>() == 100, "{alg}: {per:?}") }
    }
}
#[test] fn trace_keys_encode_identity() {
    use failcraft_engine_core::Traceable;
    assert_ne!(Event::StmtDone { txn: 1, seq: 1 }.trace_key(), Event::StmtDone { txn: 2, seq: 1 }.trace_key());
    assert_ne!(Event::Send { attempt: 7 }.trace_key(), Event::ClientTimeout { attempt: 7 }.trace_key());
}
#[test] fn backoff_bounds() {
    use failcraft_engine_core::{Xoshiro256PlusPlus, rand_core::SeedableRng};
    let mut r = Xoshiro256PlusPlus::seed_from_u64(1);
    assert_eq!(backoff_ns(&Backoff::None {}, 3, &mut r), 0);
    assert_eq!(backoff_ns(&Backoff::Fixed { ms: 7 }, 3, &mut r), 7_000_000);
    let e = Backoff::Exponential { base_ms: 50, cap_ms: 500 };
    assert_eq!([1, 2, 3, 4, 5, 64].map(|n| backoff_ns(&e, n, &mut r)), [50, 100, 200, 400, 500, 500].map(|ms| ms * 1_000_000));
    let j = Backoff::FullJitter { base_ms: 200, cap_ms: 2000 };
    assert!((1..=10).all(|n| backoff_ns(&j, n, &mut r) <= 2_000_000_000));
}
#[test] fn same_request_same_hash() {
    let req = request(tiny(json!({"kind":"naive_rmw"}), "read_committed"), scenario(200, 50, 100), "000000000000002a", 60_000);
    assert_eq!(run(&req).summary.result_hash, run(&req).summary.result_hash);
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test strategies`. Expected: FAIL (`build` is not defined).
- [ ] **Step 3: Implement** `model.rs` and `postgres.rs` per the pipeline, programs and flow above.
  - `postgres.rs` takes the store state and returns small "effects" (statement done, outcome) that `model.rs` acts on. `model.rs` must never mutate rows directly.
  - Respect the hot-path rule: no `String` or `Vec` creation in `handle`.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS, no warnings.
  - Why `-A dead_code`: Tasks 4–5 define crate-internal items (`RowLock::cancel`, `rr_conflict`, `Servers::remove`, entity fields such as `Order.captures`) that Tasks 7–11 first read.
  - Tasks 6–10 keep the flag. Task 11 drops it, so anything still unused there must be used or deleted.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: REPEATABLE READ / SERIALIZABLE, checkout retries, DB timeouts, connection gate

**Files:**
- Modify: `sims/flashsale/model/src/{postgres.rs,model.rs}`
- Create: `sims/flashsale/model/tests/isolation.rs`

**Interfaces:**
- Consumes: Task 6's pipeline, at the `[RR]` and `arm_wait_timeout` points.
- Produces:
  - **RR/SERIALIZABLE:** the two `[RR]` lines of the pipeline (snapshot taken at the first statement's submit; 40001 after a lock grant when `rr_conflict`).
  - **`arm_wait_timeout(txn)`:** schedules `WaitTimeout { txn, seq }` at `txn.submitted_ns + db_timeout_ms × 10^6`. It is armed at most once per statement. A fire with a stale `seq` or `in_service == true` does nothing; otherwise it is `abort(txn, Timeout)`.
  - **Pool waits** schedule `PoolTimeout { attempt, gen }` at the same deadline. On fire, if still queued: `pool.remove` and the `Timeout` error path.
  - **`PoolGrant::TooManyClients`:** emit `Abort{TooManyClients}` (box = postgres) and take the error path.
  - Uses `backoff_ns` (Task 6) for every checkout retry delay.
  - **Error path (purchase):**
    1. Count the error (`serialization_failures` / `db_timeouts` / `too_many_clients`).
    2. If `db_tries < retry.max_attempts`: `checkout_retries += 1`, schedule `Backoff { attempt, gen }`, then re-acquire a connection and start a fresh purchase transaction.
    3. Else the outcome is `Error`.

- [ ] **Step 1: Write the failing tests** `tests/isolation.rs`:

```rust
fn rr(strategy: Value, stock: u64, attempts: u32) -> OutcomeCounts {
    let mut d = tiny(strategy, "repeatable_read"); set(&mut d, "/boxes/1/retry/max_attempts", json!(attempts));
    run(&request(d, scenario(2, stock, 1), "000000000000002a", 60_000)).engine.model().outcome_counts()
}
#[test] fn naive_rr_raises_40001_and_never_oversells() {
    let mut d = tiny(json!({"kind":"naive_rmw"}), "repeatable_read"); set(&mut d, "/boxes/1/retry/max_attempts", json!(2));
    let r = run(&request(d, scenario(2, 1, 1), "000000000000002a", 60_000));
    let (s, o) = (r.engine.model().stock_view(0), r.engine.model().outcome_counts());
    assert_eq!((o.serialization_failures, o.ok, o.sold_out, s.confirmed, s.lost_updates), (1, 1, 1, 1, 0));
}
#[test] fn select_for_update_rr_waiter_gets_40001() { let o = rr(json!({"kind":"select_for_update"}), 1, 2); assert_eq!((o.serialization_failures, o.ok, o.sold_out), (1, 1, 1)); }
#[test] fn conditional_rr_40001_then_sold_out()     { let o = rr(json!({"kind":"conditional_update"}), 1, 2); assert_eq!((o.serialization_failures, o.ok, o.sold_out), (1, 1, 1)); }
#[test] fn optimistic_rr_raises_40001_not_zero_rows() { let o = rr(json!({"kind":"optimistic","max_retries":3}), 2, 2); assert_eq!((o.serialization_failures, o.optimistic_conflicts, o.ok), (1, 0, 2)); }
#[test] fn serializable_behaves_like_repeatable_read() {
    for st in [json!({"kind":"naive_rmw"}), json!({"kind":"conditional_update"})] {
        let mut a = tiny(st.clone(), "repeatable_read"); let mut b = tiny(st, "serializable");
        set(&mut a, "/boxes/1/retry/max_attempts", json!(2)); set(&mut b, "/boxes/1/retry/max_attempts", json!(2));
        let ra = run(&request(a, scenario(50, 10, 20), "000000000000002a", 60_000));
        let rb = run(&request(b, scenario(50, 10, 20), "000000000000002a", 60_000));
        assert_eq!(ra.summary.result_hash, rb.summary.result_hash);
    }
}
#[test] fn checkout_retry_exhaustion_returns_error() { let o = rr(json!({"kind":"conditional_update"}), 1, 1); assert_eq!((o.serialization_failures, o.error, o.ok), (1, 1, 1)); }
#[test] fn db_timeout_aborts_lock_waiters() {
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":50_000_000})); set(&mut d, "/boxes/1/db_timeout_ms", json!(10));
    let o = run(&request(d, scenario(2, 5, 1), "000000000000002a", 60_000)).engine.model().outcome_counts();
    assert_eq!((o.db_timeouts, o.error, o.ok), (1, 1, 1));
}
#[test] fn too_many_clients_surfaces_and_run_finishes() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(2)); set(&mut d, "/boxes/1/threads_per_replica", json!(8)); set(&mut d, "/boxes/1/pool_size", json!(10));
    set(&mut d, "/boxes/2/max_connections", json!(5)); set(&mut d, "/boxes/1/retry", json!({"max_attempts":5,"backoff":{"kind":"fixed","ms":10}}));
    let r = run(&request(d, scenario(50, 1000, 10), "000000000000002a", 60_000)); let o = r.engine.model().outcome_counts();
    assert!(o.too_many_clients > 0 && o.checkout_retries > 0, "{o:?}");
    assert!(!r.summary.truncated); assert_eq!(o.unresolved_attempts, 0);
}
#[test] fn rr_hot_row_no_backoff_terminates() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "repeatable_read"); set(&mut d, "/boxes/1/retry/max_attempts", json!(50));
    let r = run(&request(d, scenario(200, 100, 100), "000000000000002a", 600_000)); let o = r.engine.model().outcome_counts();
    assert!(!r.summary.truncated); assert_eq!(o.unresolved_attempts, 0); assert!(o.serialization_failures > 0);
    assert_eq!(r.engine.model().stock_view(0).lost_updates, 0);
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test isolation`. Expected: FAIL (RR is not implemented, so there are no 40001s).
- [ ] **Step 3: Implement** the RR lines, wait timeouts, pool timeouts, the gate error and `backoff_ns` with the checkout retry loop.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS, including Task 6's tests unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Payment, confirm, cancel and restore

**Files:**
- Modify:
  - `sims/flashsale/model/src/{model.rs,postgres.rs}`
  - `sims/flashsale/model/tests/common/mod.rs` (`with_pay` and `late_capture_run`, which Tasks 10 and 11 also use)
- Create: `sims/flashsale/model/tests/payment.rs`

**Interfaces:**
- Consumes: Task 6 programs (Restore, Confirm rows), Task 7 error path.
- Produces:
  - **Payment call** (purchase committed with `needs_payment`): from the payment box stream, draw `failed = unit_f64 < fail_prob`, then `latency = latency.sample()`, always in this order. Let `deadline = min(timeout_ms, payment_window_ms) × 10^6` (D4).
    - If `latency ≤ deadline`, schedule `PaymentDone{attempt}` at +latency.
    - Otherwise schedule `PaymentDeadline{attempt}` at +deadline, plus `LateCapture{order}` at +latency when `!failed`.
  - **`PaymentDone`:**
    - Not failed: emit `PaymentCaptured` (box = payment) and record it on the order (`capture_ev`, `captures += 1`), then run the Confirm transaction.
    - Failed: emit `PaymentFailed` and run the Restore transaction.
  - **`PaymentDeadline`:** emit `Abort{PaymentTimeout}` (box = checkout) and run the Restore transaction.
  - **`LateCapture`:** emit `PaymentCaptured` and record it on the (by then cancelled or cancelling) order. This is the "capture with no order" mismatch.
  - **Compensating transactions** (Confirm, Restore) re-acquire a connection. On any DB error or optimistic conflict they retry after `backoff_ns(checkout.retry.backoff, n)` with **no attempt cap** (D7).
  - **Outcomes:** Confirm commit → `Ok`; Restore commit → `PaymentFailed`.
  - **Accessor:** `pub fn payment_view(&self) -> PaymentView { captured: u64, failed: u64, timed_out: u64, late_captures: u64, orders_pending: u64, orders_confirmed: u64, orders_cancelled: u64 }`.

- [ ] **Step 1: Write the failing tests.**
  - In `tests/common/mod.rs`:
    - `pub fn with_pay(d: Value, latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> Value` takes a `tiny()` design. It appends a `payment` box `pay` with latency `{"kind":"constant","ns":latency_ns}`, plus a `checkout → pay` `payment_provider` link.
    - `pub fn late_capture_run() -> Run` runs `with_pay(tiny(json!({"kind":"conditional_update"}), "read_committed"), 100_000_000, 0.0, 50)` on `scenario(1, 5, 1)`, with seed `000000000000002a` and 60 000 ms.
  - `tests/payment.rs`:

```rust
#[allow(clippy::too_many_arguments)]   // 8 knobs; clippy's limit is 7 and Step 4 runs -D warnings
fn go(strategy: Value, iso: &str, lat_ms: u64, fail: f64, timeout_ms: u32, window_ms: u32, buyers: u32, stock: u64) -> Run {
    let d = with_pay(tiny(strategy, iso), lat_ms * 1_000_000, fail, timeout_ms);
    let mut s = scenario(buyers, stock, 1); set(&mut s, "/payment_window_ms", json!(window_ms));
    run(&request(d, s, "000000000000002a", 60_000))
}
#[test] fn payment_success_confirms_order() {
    let r = go(json!({"kind":"conditional_update"}), "read_committed", 100, 0.0, 2000, 900_000, 1, 5);
    let (p, s, o) = (r.engine.model().payment_view(), r.engine.model().stock_view(0), r.engine.model().outcome_counts());
    assert_eq!((p.captured, p.orders_confirmed, s.confirmed, s.row_value, s.true_remaining, o.ok), (1, 1, 1, 4, 4, 1));
}
#[test] fn payment_failure_cancels_and_restores() {
    for st in [json!({"kind":"naive_rmw"}), json!({"kind":"select_for_update"}), json!({"kind":"optimistic","max_retries":3}), json!({"kind":"conditional_update"})] {
        let r = go(st, "read_committed", 100, 1.0, 2000, 900_000, 1, 5);
        let (p, s, o) = (r.engine.model().payment_view(), r.engine.model().stock_view(0), r.engine.model().outcome_counts());
        assert_eq!((p.failed, p.orders_cancelled, s.confirmed, s.row_value, s.true_remaining, o.payment_failed), (1, 1, 0, 5, 5, 1));
    }
}
#[test] fn payment_timeout_late_capture_is_recorded() {
    let p = late_capture_run().engine.model().payment_view();
    assert_eq!((p.timed_out, p.late_captures, p.orders_cancelled, p.orders_confirmed), (1, 1, 1, 0));
}
#[test] fn payment_window_shorter_than_timeout_wins() {
    let p = go(json!({"kind":"conditional_update"}), "read_committed", 30, 0.0, 50, 20, 1, 5).engine.model().payment_view();
    assert_eq!((p.timed_out, p.late_captures), (1, 1));
}
#[test] fn restores_always_land() {
    let r = go(json!({"kind":"naive_rmw"}), "repeatable_read", 5, 1.0, 2000, 900_000, 100, 1000);
    let (p, s, o) = (r.engine.model().payment_view(), r.engine.model().stock_view(0), r.engine.model().outcome_counts());
    assert!(!r.summary.truncated); assert_eq!(o.unresolved_attempts, 0);
    assert_eq!(p.orders_cancelled, s.orders_created); assert_eq!((s.row_value, s.true_remaining), (1000, 1000));
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test payment`. Expected: FAIL.
- [ ] **Step 3: Implement** the payment events and compensating transactions per the Interfaces block.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Buyer behaviour, idempotency, per-user limit

> **P6a dependency PD1 (binding, controller-injected):** expose a pure, deterministic, design-independent `pub fn buyer_schedule(scenario: &Scenario, seed: Seed) -> Vec<ScheduledBuyer>` (arrival time ns, buyer id, rank, double-click plan, retry policy draws) built only from the scenario and keyed RNG streams. The model MUST consume this same function (common random numbers), and the real-mode Go traffic generator will call it through a WASI build. Add a unit test asserting the schedule is identical for two different designs with the same scenario+seed. Goldens must be unaffected or regenerated with a documented reason.

**Files:**
- Modify:
  - `sims/flashsale/model/src/{model.rs,postgres.rs}`
  - `sims/flashsale/model/tests/common/mod.rs` (`double_click_run`, which Task 10 also uses)
- Create: `sims/flashsale/model/tests/buyers.rs`

**Interfaces:**
- Consumes: D2, D3, D7, D8 and D9; `backoff_ns`; buyer streams created in Task 6's `init`.
- Produces:
  - **First send:** emit `Arrive` (box = buyers). If `buyer.double_click`, create the double-click attempt and schedule its `Send` at +`dc_delay_ns`. Every `Send` schedules `ClientTimeout{attempt}` at +`timeout_ms`.
  - **`ClientTimeout`** (when `!client_done`): set `client_done`, count `client_timeout`, emit `Rejected{ClientTimeout}` (box = buyers). Then treat it as a retryable result for the primary chain.
  - **Primary-chain result:**
    - A business outcome ends the buyer (`done = true`).
    - `Error` or a client timeout with `tries < max_attempts` gives `buyer_retries += 1` and `ClientRetry{buyer}` at +`backoff_ns(buyer.retry.backoff, tries, buyer.stream)`, which sends a new primary attempt with the same key.
    - Server-side work for a timed-out attempt continues. Its late response only updates server-side counters.
  - **Idempotency hook** (thread granted, `idempotency: true`), keyed on `buyer.idem`:

    | Key state | Action |
    |---|---|
    | `Done(o)` | Respond `o` at once |
    | `InFlight` | Push the attempt onto the waiter list and hold the thread |
    | `Free` | Set `InFlight{owner}` |

    When the owner responds with outcome `o`:
    - the key becomes `Done(o)`, or `Free` if `o == Error`;
    - each waiter responds `o` and releases its thread, in FIFO list order.
  - **`CountUserOrders`:** walk the buyer's order list and count orders with status `Pending | Confirmed` and `commit_seq <= txn.view.seq`. If the count is ≥ the limit, the outcome is `LimitExceeded` (issue `Commit`, then end). This is racy by design (D9).
  - **`InsertOrder` with `unique_constraint`:** if the buyer has any order with status `Uncommitted | Pending | Confirmed` for this SKU: emit `Abort{UniqueViolation}`, count `unique_violations`, abort, and set the outcome to `LimitExceeded` (never retried).
  - **Sold out:** a `SoldOut` outcome emits `Rejected{SoldOut}` (box = checkout).
    - The deciding statement's `observed_truth` and read `Ev` stay on the txn.
    - Task 10 adds the `truth.sold_out(observed_truth, read_ev, rejected_ev)` call at this point, because `Truth` does not exist before Task 10.
  - **Accessor:** `pub fn confirmed_orders_of(&self, buyer: u32) -> u32`.

- [ ] **Step 1: Write the failing tests** `tests/buyers.rs`:

```rust
fn slow_design(idempotency: bool, check: &str) -> Value {   // conditional, app 3 s, buyer timeout 1 s → the retry overlaps the original
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":3_000_000_000u64}));
    set(&mut d, "/boxes/1/idempotency", json!(idempotency)); set(&mut d, "/boxes/1/per_user_limit_check", json!(check)); d
}
fn one_buyer(retry: Value, timeout_ms: u32, dc: f64, dc_delay_ns: u64) -> Value {
    let mut s = scenario(1, 10, 1); set(&mut s, "/buyers/retry", retry); set(&mut s, "/buyers/timeout_ms", json!(timeout_ms));
    set(&mut s, "/buyers/double_click_prob", json!(dc)); set(&mut s, "/buyers/double_click_delay", json!({"kind":"constant","ns":dc_delay_ns}));
    if dc > 0.0 || timeout_ms < 3000 { set(&mut s, "/skus/0/per_user_limit", json!(1)); } s
}
fn confirmed(d: Value, s: Value) -> (u32, OutcomeCounts) { let r = run(&request(d, s, "000000000000002a", 60_000)); (r.engine.model().confirmed_orders_of(0), r.engine.model().outcome_counts()) }
const RETRY2: fn() -> Value = || json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":100}});

#[test] fn client_timeout_then_retry_duplicates_without_idempotency() {
    let (n, o) = confirmed(slow_design(false, "none"), one_buyer(RETRY2(), 1000, 0.0, 0));
    assert_eq!((n, o.client_timeout, o.buyer_retries), (2, 2, 1));
}
#[test] fn idempotency_on_retry_waits_for_in_flight_result() {
    let (n, o) = confirmed(slow_design(true, "none"), one_buyer(RETRY2(), 5000, 0.0, 0));
    assert_eq!(n, 1); assert_eq!(o.buyer_retries, 0);
    let (n, _) = confirmed(slow_design(true, "none"), one_buyer(RETRY2(), 1000, 0.0, 0));
    assert_eq!(n, 1);
}
#[test] fn double_click_same_key() {
    assert_eq!(double_click_run(false).engine.model().confirmed_orders_of(0), 2);
    assert_eq!(double_click_run(true).engine.model().confirmed_orders_of(0), 1);
}
#[test] fn naive_per_user_check_races() {
    let mut d = slow_design(false, "naive"); set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":2_000_000}));
    assert_eq!(confirmed(d, one_buyer(json!({"max_attempts":1,"backoff":{"kind":"none"}}), 10_000, 1.0, 100_000)).0, 2);
}
#[test] fn unique_constraint_blocks_second_order() {
    let mut d = slow_design(false, "unique_constraint"); set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":2_000_000}));
    let (n, o) = confirmed(d, one_buyer(json!({"max_attempts":1,"backoff":{"kind":"none"}}), 10_000, 1.0, 100_000));
    assert_eq!((n, o.unique_violations, o.limit_exceeded), (1, 1, 1));
}
#[test] fn sold_out_stops_the_buyer() {
    let mut s = scenario(20, 0, 10); set(&mut s, "/buyers/retry", json!({"max_attempts":5,"backoff":{"kind":"none"}}));
    let o = run(&request(tiny(json!({"kind":"conditional_update"}), "read_committed"), s, "000000000000002a", 60_000)).engine.model().outcome_counts();
    assert_eq!((o.sold_out, o.buyer_retries), (20, 0));
}
#[test] fn buyer_behaviour_is_design_independent() {
    // same seed + scenario, different designs → identical (rank, double_click) per buyer
    let mut s = scenario(500, 100, 500); set(&mut s, "/buyers/double_click_prob", json!(0.3));
    let a = try_build(&request(tiny(json!({"kind":"naive_rmw"}), "read_committed"), s.clone(), "0000000000000007", 1)).unwrap();
    let b = try_build(&request(slow_design(true, "naive"), s, "0000000000000007", 1)).unwrap();
    assert_eq!(a.model().buyer_plans(), b.model().buyer_plans());
}
```

  - `pub fn buyer_plans(&self) -> Vec<(u32 /*rank*/, bool /*double_click*/, u64 /*dc_delay_ns*/)>` is a test accessor, added in this task.
  - `tests/common/mod.rs` gains `pub fn double_click_run(idempotency: bool) -> Run`. It runs one buyer who double-clicks, with seed `000000000000002a` and 60 000 ms:
    - **Design:** `tiny(json!({"kind":"conditional_update"}), "read_committed")` with `/boxes/1/app_time` = `constant{2_000_000}`, `/boxes/1/idempotency` = `idempotency`, and `per_user_limit_check` `"none"`.
    - **Scenario:** `scenario(1, 10, 1)` with `/buyers/retry` = `{max_attempts 1, backoff none}`, `/buyers/timeout_ms` 10000, `/buyers/double_click_prob` 1.0, `/buyers/double_click_delay` = `constant{1_000_000}` and `/skus/0/per_user_limit` 1.

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test buyers`. Expected: FAIL.
- [ ] **Step 3: Implement** per the Interfaces block. Waiter and order lists are intrusive `u32` links, so no per-event allocation is needed.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Truth ledger, the six checks, witnesses and `FlashSaleSummary`

> **P6a dependencies PD2 + PD3 (binding, controller-injected):** (PD2) implement the six checks as pure functions `pub fn evaluate(facts: &CheckFacts) -> Vec<Check>` in a `checks` module, where `CheckFacts` is a plain serde struct of run facts (initial stock per SKU, confirmed orders with idempotency keys and buyer ids, captures, sold-out rejections with true-stock-at-time, buyer arrival ranks, witness event ids). The model builds CheckFacts from its truth; real mode (P6a) will build it from DB state + request ledger and call the same function via WASI. (PD3) add `estimate: bool` to the output `Check` type (serde default false, skip when false; schema export updated) so real-mode estimates such as undersold can be labelled. Unit-test `evaluate` directly with hand-built facts for every check.

**Files:**
- Create: `sims/flashsale/model/src/truth.rs` (unit tests inline), `sims/flashsale/model/tests/checks.rs`
- Modify:
  - `sims/flashsale/model/src/model.rs` (`sim_summary`, `emit`, and the `lost_update` / `sold_out` calls)
  - `sims/flashsale/model/src/lib.rs` (`mod truth; pub use truth::WITNESS_CAP;`)
  - `sims/flashsale/model/tests/common/mod.rs` (`summary`, `kind_name`)

**Interfaces:**
- Consumes: entities, `Ev`, the run state of Tasks 6–9.
- Produces (`truth.rs`):
  - `pub const WITNESS_CAP: usize = 100;`
  - `pub struct Truth { lost: Vec<[Option<Ev>; 4]>, undersold: u64, undersold_w: Vec<[Ev; 2]>, ring: VecDeque<Ev> /* cap 256 */, next_id: u64 }`. Vectors are reserved to the cap at init; pushes beyond the cap are counted, not stored.
  - `pub fn new() -> Truth` (reserves the vectors) and `pub fn undersold_count(&self) -> u64`. The inline test uses both.
  - `pub fn emit(&mut self, t_ns: u64, box_ix: u16, buyer: u32, attempt: u32, kind: EvKind) -> Ev`. It increments `next_id`, pushes to the debug ring (dropping the front when full) and returns the `Ev`.
  - `pub fn lost_update(&mut self, w: [Option<Ev>; 4])`
  - `pub fn sold_out(&mut self, observed_truth: i64, read: Ev, rejected: Ev)`, which counts an undersell iff `observed_truth > 0`.
  - `pub fn recent(&self) -> impl Iterator<Item = &Ev>`. This is the debug ring; it is not in the output contract. Nothing calls it yet, so it carries `#[allow(dead_code)] // debug ring; P3 drill-down reads it`.
  - `pub fn fairness(winner_ranks: impl Iterator<Item = u32>, stock: u64) -> f64`:

```rust
let (mut winners, mut early) = (0u64, 0u64);
for r in winner_ranks { winners += 1; if u64::from(r) < stock { early += 1; } }
if winners == 0 { 1.0 } else { early as f64 / winners as f64 }
```

  - `pub fn build_summary(state: SummaryInput<'_>) -> FlashSaleSummary`. `SummaryInput` borrows `orders`, `buyers` (ranks), the per-SKU rows and truth, `box_ids`, `sku_ids`, `limits`, `latency: HistSummary` and `&Truth`. Rules (D11, D12; checks in `CheckId` order):
    - `oversold`: value Σ max(0, confirmed − initial). If value > 0: `fail` with witnesses = `lost` (each `[read_A, read_B, write_A, write_B]` without the `None`s). Else `pass` with `[]`.
    - `undersold`: value = the count; `fail` with the `[read, rejected]` witnesses when > 0.
    - `duplicate_orders`: group confirmed orders by `key`, in order-id order. Value = Σ(count − 1). Witness per key = its orders' `created_ev` ids.
    - `per_user_limit`: buyers whose confirmed count > the SKU's `per_user_limit` (skipped when `None`). Witness = their confirmed orders' `created_ev` ids.
    - `payment_order_match`: judge only settled orders (`Confirmed | Cancelled` with `needs_payment`). Mismatches:
      - cancelled with `captures > 0` → `[created, capture]`;
      - confirmed with `captures == 0` → `[created]`;
      - `captures > 1` → `[created, capture]`.
    - `fairness`: `fairness(ranks of buyers with ≥ 1 confirmed SKU-0 order, initial stock of SKU 0)`. `warn` with witnesses `[created_ev]` of out-of-cutoff winners when < 0.90; `pass` otherwise. It never fails.
    - Every witness list is truncated to `WITNESS_CAP`.
    - `witness_events`: every `Ev` referenced by any emitted witness, sorted by id, deduplicated, and converted to `DomainEvent`. Indices map through `box_ids` / `sku_ids`.
    - `skus`: one `SkuOutcome` per SKU.
    - `latency`: a run-wide `hdrhistogram::Histogram<u64>` (3 sig figs) fed with every client-observed attempt latency. A timed-out attempt records `timeout_ms` (censored).
  - `FlashSale::sim_summary` → `serde_json::to_value(build_summary(..))`.

- [ ] **Step 1: Write the failing tests.** Inline in `truth.rs`:

```rust
#[test] fn fairness_share() {
    assert_eq!(fairness([0, 1, 2, 3].into_iter(), 4), 1.0);
    assert_eq!(fairness([0, 1, 5, 9].into_iter(), 2), 0.5);
    assert_eq!(fairness(std::iter::empty(), 0), 1.0);
}
#[test] fn undersell_counts_only_when_truth_positive() {
    let mut t = Truth::new(); let r = t.emit(1, 0, 0, 0, EvKind::Read { sku: 0, value: 0 }); let x = t.emit(2, 0, 0, 0, EvKind::Rejected(RejectReason::SoldOut));
    t.sold_out(0, r, x); t.sold_out(1, r, x);
    assert_eq!(t.undersold_count(), 1);
}
```

  `tests/checks.rs`. `tests/common/mod.rs` gains two helpers:
  - `pub fn summary(r: &Run) -> FlashSaleSummary`, which parses `r.summary.sim_summary`;
  - `pub fn kind_name(events: &[DomainEvent], id: u64) -> &'static str`, which returns the `DomainEventKind` serde tag of event `id`.

```rust
#[test] fn summary_has_six_checks_in_order() {
    let s = summary(&run(&request(tiny(json!({"kind":"conditional_update"}), "read_committed"), scenario(10, 5, 10), "000000000000002a", 60_000)));
    assert_eq!(s.checks.iter().map(|c| c.id).collect::<Vec<_>>(), [Oversold, Undersold, DuplicateOrders, PerUserLimit, PaymentOrderMatch, Fairness]);
    assert!(s.checks.iter().all(|c| c.status == CheckStatus::Pass && c.witnesses.is_empty()));
}
#[test] fn oversold_with_lost_update_witnesses() {
    let s = summary(&run(&request(tiny(json!({"kind":"naive_rmw"}), "read_committed"), scenario(2, 1, 1), "000000000000002a", 60_000)));
    let c = &s.checks[0]; assert_eq!((c.status, c.value, c.witnesses.len()), (CheckStatus::Fail, 1.0, 1));
    let kinds: Vec<&str> = c.witnesses[0].iter().map(|id| kind_name(&s.witness_events, *id)).collect();
    assert_eq!(kinds, ["read", "read", "write", "write"]);
    let ids: Vec<u64> = s.witness_events.iter().map(|e| e.id).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
    assert!(c.witnesses[0].iter().all(|id| s.witness_events.iter().any(|e| e.id == *id && e.box_id.as_str() == "pg")));
    assert_eq!(s.checks[5].status, CheckStatus::Warn);   // 2 winners for 1 unit → share 0.5
}
#[test] fn duplicate_and_per_user_checks() {   // Task 9 double-click without idempotency or limit check, limit 1
    let s = summary(&double_click_run(false));
    assert_eq!((s.checks[2].status, s.checks[2].value, s.checks[2].witnesses[0].len()), (CheckStatus::Fail, 1.0, 2));
    assert_eq!((s.checks[3].status, s.checks[3].value), (CheckStatus::Fail, 1.0));
    assert_eq!(summary(&double_click_run(true)).checks[2].status, CheckStatus::Pass);
}
#[test] fn payment_order_match_flags_late_capture() {   // Task 8 timeout scenario
    let s = summary(&late_capture_run());
    let c = &s.checks[4]; assert_eq!((c.status, c.value), (CheckStatus::Fail, 1.0));
    let kinds: Vec<&str> = c.witnesses[0].iter().map(|id| kind_name(&s.witness_events, *id)).collect();
    assert_eq!(kinds, ["order_created", "payment_captured"]);
}
#[test] fn degenerate_scenarios_have_defined_checks() {
    for (stock, buyers) in [(0u64, 50u32), (10, 1)] {
        let s = summary(&run(&request(tiny(json!({"kind":"conditional_update"}), "read_committed"), scenario(buyers, stock, 10), "000000000000002a", 60_000)));
        assert!(s.checks.iter().all(|c| c.status == CheckStatus::Pass), "{stock}/{buyers}: {:?}", s.checks);
        assert_eq!(s.checks[5].value, 1.0);
    }
}
#[test] fn cut_off_run_judges_only_settled_state() {
    let d = with_pay(tiny(json!({"kind":"conditional_update"}), "read_committed"), 100_000_000, 0.0, 2000);
    let s = summary(&run(&request(d, scenario(5, 10, 1), "000000000000002a", 50)));   // ends while payments are in flight
    assert!(s.checks.iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s.checks);
}
#[test] fn witness_lists_are_capped() {
    let mut d = tiny(json!({"kind":"naive_rmw"}), "read_committed"); set(&mut d, "/boxes/1/threads_per_replica", json!(16)); set(&mut d, "/boxes/1/pool_size", json!(16));
    let s = summary(&run(&request(d, scenario(2000, 100, 200), "000000000000002a", 60_000)));
    assert_eq!(s.checks[0].status, CheckStatus::Fail); assert_eq!(s.checks[0].witnesses.len(), WITNESS_CAP);
}
```

  `double_click_run(idem)` (Task 9) and `late_capture_run()` (Task 8) come from `tests/common/mod.rs`.

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test checks`. Expected: FAIL (`sim_summary` is `Null`).
- [ ] **Step 3: Implement** `truth.rs` and wire `emit`, `lost_update` and `sold_out` into the model.
  - Every existing `emit` call site is now `self.truth.emit(..)`.
  - Rows store `last_read`/`last_write` from Task 5.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Metrics wiring (shared IDs, handles registered at init)

**Files:**
- Create: `sims/flashsale/model/src/metrics.rs`, `sims/flashsale/model/tests/metrics.rs`
- Modify: `sims/flashsale/model/src/model.rs` (call sites), `sims/flashsale/model/src/lib.rs` (`mod metrics;`)

**Interfaces:**
- Consumes: `Metrics::{counter, gauge, histogram, inc, set_gauge, observe_ns}`, `metric_id`.
- Produces: `pub struct Handles` with per-box `Vec`s indexed by box index (or by store/checkout index), built by `Handles::register(ctx: &mut Ctx<Event>, topo: &Topology, sku_ids: &[Ident]) -> Handles` in `init`. This is the only place IDs are formatted. The exact IDs (`b` = box id, `s` = SKU id) are:

  | Box | Counters | Gauges | Histograms |
  |---|---|---|---|
  | buyers | `requests_total{box=b,outcome=o}`, o ∈ `ok, sold_out, payment_failed, limit_exceeded, error, timeout`<br>`retries_total{box=b}` | — | `latency_ns{box=b}` |
  | load_balancer | `requests_total{box=b,outcome="forwarded"}` | — | — |
  | checkout | `requests_total{box=b,outcome=o}`, o ∈ `ok, sold_out, payment_failed, limit_exceeded, error`<br>`errors_total{box=b,code=c}`, c ∈ `40001, timeout, too_many_clients, unique_violation`<br>`retries_total{box=b}` (DB retries + optimistic re-runs) | `queue_depth{box=b}` (requests waiting for a thread, summed over replicas) | `pool_wait_ns{box=b}` (every acquisition, including 0) |
  | postgres | `requests_total{box=b,outcome=o}`, o ∈ `commit, abort`<br>`lock_waits_total{box=b}` | `queue_depth{box=b}` (CPU run queue)<br>`db_connections{box=b}` (open)<br>`cpu_busy{box=b}` | `lock_wait_ns{box=b,sku=s}` (every lock grant, including 0) |
  | payment | `requests_total{box=b,outcome=o}`, o ∈ `captured, failed, timeout` | — | — |
  | per SKU | `orders_confirmed_total{sku=s}` | `stock_remaining{sku=s}` (row value)<br>`stock_true{sku=s}` (truth)<br>`oversold_units{sku=s}` (max(0, confirmed − initial)) | — |

  - `init` sets every gauge to its initial value (stock gauges to `initial`, the others to 0), so the first bucket carries them.
  - Each counter increment sits next to the matching `OutcomeCounts` increment.

- [ ] **Step 1: Write the failing tests** `tests/metrics.rs`:

```rust
#[test] fn metric_ids_registered_and_emitted() {
    let d = with_pay(tiny(json!({"kind":"conditional_update"}), "read_committed"), 1_000_000, 0.5, 2000);
    let r = run(&request(d, scenario(200, 50, 200), "000000000000002a", 60_000));
    let (o, s) = (r.engine.model().outcome_counts(), r.engine.model().stock_view(0));
    let c = |id: &str| r.counters.get(id).copied().unwrap_or(0);
    assert_eq!(c(r#"requests_total{box="buyers",outcome="ok"}"#), o.ok);
    assert_eq!(c(r#"requests_total{box="buyers",outcome="sold_out"}"#), o.sold_out);
    assert_eq!(c(r#"orders_confirmed_total{sku="sku-0"}"#), s.confirmed);
    assert!(c(r#"requests_total{box="pay",outcome="failed"}"#) > 0);
    let last = r.buckets.last().unwrap();
    assert_eq!(last.gauges[r#"stock_remaining{sku="sku-0"}"#], s.row_value as f64);
    assert_eq!(last.gauges[r#"stock_true{sku="sku-0"}"#], s.true_remaining as f64);
    assert_eq!(last.gauges[r#"oversold_units{sku="sku-0"}"#], 0.0);
    assert!(r.buckets.iter().any(|b| b.histograms.contains_key(r#"latency_ns{box="buyers"}"#)));
    assert!(r.buckets.iter().any(|b| b.histograms.contains_key(r#"lock_wait_ns{box="pg",sku="sku-0"}"#)));
    assert_eq!(r.buckets[0].gauges[r#"cpu_busy{box="pg"}"#].fract(), 0.0);
}
#[test] fn error_and_retry_counters_mirror_outcomes() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "repeatable_read"); set(&mut d, "/boxes/1/retry/max_attempts", json!(3));
    let r = run(&request(d, scenario(100, 20, 50), "000000000000002a", 60_000)); let o = r.engine.model().outcome_counts();
    assert_eq!(r.counters.get(r#"errors_total{box="checkout",code="40001"}"#).copied().unwrap_or(0), o.serialization_failures);
    assert_eq!(r.counters.get(r#"retries_total{box="checkout"}"#).copied().unwrap_or(0), o.checkout_retries);
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test metrics`. Expected: FAIL (no metrics are emitted).
- [ ] **Step 3: Implement** `Handles` and the call sites. There is no `metric_id` or `format!` call outside `Handles::register`.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS. Earlier tests are unchanged, because metrics never feed the trace hash.
  - This is the first strict clippy run since Task 5: there is no `-A dead_code`. Use or delete anything that is still unused.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Presets, scenarios, qualitative tests, analytic lock test, undersell demo, conformance vectors

**Files:**
- Create:
  - `testdata/flashsale/presets/{01-naive-rmw,02-select-for-update,03-optimistic-retry,04-conditional-update}.json` (each a `Design`; box order `buyers, lb, checkout, pg, pay` per D14). These are the content-contract preset ids that the stories link to; 05–10 are reserved.
  - `testdata/flashsale/scenarios/{alibaba-2012-mini,undersell-demo}.json` (each a `Scenario`, D13/D15)
  - `testdata/conformance/flashsale.json`
  - `sims/flashsale/model/tests/{presets.rs,analytic.rs,conformance.rs}`
- Modify: `sims/flashsale/model/tests/common/mod.rs` (`preset(name)`, `scenario_file(name)` read from `testdata/flashsale/` via `CARGO_MANIFEST_DIR`)

**Interfaces:**
- Consumes: `build`, `FlashSaleSummary`, `Run.counters`, the D13–D15 values.
- Produces:
  - **Conformance file format** (paths are relative to `testdata/`):

```json
{"version":1,"seed":"000000000000002a","duration_ms":60000,"scenario":"flashsale/scenarios/alibaba-2012-mini.json",
 "cases":[
  {"name":"p1-naive-rc","preset":"flashsale/presets/01-naive-rmw.json","patch":{},
   "expect":{"checks":{"oversold":"fail"},"lost_update_witnesses":true}},
  {"name":"p1-naive-rr","preset":"flashsale/presets/01-naive-rmw.json","patch":{"/boxes/3/isolation":"repeatable_read"},
   "expect":{"checks":{"oversold":"pass"},"counters_gt0":["errors_total{box=\"checkout\",code=\"40001\"}"]}},
  {"name":"p2-select-for-update","preset":"flashsale/presets/02-select-for-update.json","patch":{},"expect":{"checks":{"oversold":"pass"}}},
  {"name":"p3-optimistic-retry","preset":"flashsale/presets/03-optimistic-retry.json","patch":{},
   "expect":{"checks":{"oversold":"pass"},"counters_gt0":["retries_total{box=\"checkout\"}"]}},
  {"name":"p4-conditional-update","preset":"flashsale/presets/04-conditional-update.json","patch":{},
   "expect":{"checks":{"oversold":"pass","undersold":"pass","duplicate_orders":"pass","per_user_limit":"pass","payment_order_match":"pass"}}},
  {"name":"p1-naive-restore-undersell","preset":"flashsale/presets/01-naive-rmw.json","scenario":"flashsale/scenarios/undersell-demo.json",
   "seed":"<UNDERSELL_SEED>","patch":{"/boxes/4/latency":{"kind":"exponential","mean_ns":100000000},"/boxes/4/fail_prob":0.2,"/boxes/4/timeout_ms":5000},
   "expect":{"checks":{"undersold":"fail"}}}]}
```

  - A case's `scenario`, `seed` and `duration_ms` override the top-level ones. `patch` is JSON-pointer → value applied to the design.
  - P6 real mode reuses this file. Expectations name only qualitative outcomes, never numbers.

- [ ] **Step 1: Write the data files** with the exact D13–D15 values. `Dist` values are in ns (2 ms = `2000000`).
  - Then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome format --write testdata/flashsale testdata/conformance`.
  - This is needed because `make ci`'s `biome check .` also formats `testdata/**/*.json`, and it would reject hand-wrapped JSON.
- [ ] **Step 2: Write the failing tests.** `tests/presets.rs`:

```rust
fn go(p: &str, patch: &[(&str, Value)]) -> (Run, FlashSaleSummary) {
    let mut d = preset(p); for (ptr, v) in patch { set(&mut d, ptr, v.clone()); }
    let r = run(&request(d, scenario_file("alibaba-2012-mini"), "000000000000002a", 60_000)); let s = summary(&r); (r, s)
}
#[test] fn p1_naive_oversells_with_lost_update_witnesses() {
    let (_, s) = go("01-naive-rmw", &[]); let c = &s.checks[0];
    assert_eq!(c.status, CheckStatus::Fail); assert!(c.value > 0.0 && !c.witnesses.is_empty());
    for w in &c.witnesses { assert_eq!(w.iter().map(|id| kind_name(&s.witness_events, *id)).collect::<Vec<_>>(), ["read", "read", "write", "write"]); }
}
#[test] fn p2_select_for_update_correct_but_slower_than_p4() {
    let (_, s2) = go("02-select-for-update", &[]); let (_, s4) = go("04-conditional-update", &[]);
    assert_eq!(s2.checks[0].value, 0.0); assert!(s2.latency.p99_ns > s4.latency.p99_ns, "{} vs {}", s2.latency.p99_ns, s4.latency.p99_ns);
}
#[test] fn p3_optimistic_correct_with_retries() {
    let (r, s) = go("03-optimistic-retry", &[]);
    assert_eq!(s.checks[0].value, 0.0); assert!(r.counters[r#"retries_total{box="checkout"}"#] > 0);
}
#[test] fn p4_conditional_update_passes_every_check() {
    let (_, s) = go("04-conditional-update", &[]);
    assert!(s.checks.iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s.checks);
}
#[test] fn p1_under_repeatable_read_no_oversell_but_40001() {
    let (r, s) = go("01-naive-rmw", &[("/boxes/3/isolation", json!("repeatable_read"))]);
    assert_eq!(s.checks[0].value, 0.0); assert!(r.counters[r#"errors_total{box="checkout",code="40001"}"#] > 0);
}
const UNDERSELL_SEED: &str = "<pinned in Step 4>";
fn undersell_request(seed: &str) -> RunRequest {
    let mut d = preset("01-naive-rmw");
    set(&mut d, "/boxes/4/latency", json!({"kind":"exponential","mean_ns":100_000_000})); set(&mut d, "/boxes/4/fail_prob", json!(0.2)); set(&mut d, "/boxes/4/timeout_ms", json!(5000));
    request(d, scenario_file("undersell-demo"), seed, 60_000)
}
#[test] fn naive_restore_can_undersell() {
    let s = summary(&run(&undersell_request(UNDERSELL_SEED))); let c = &s.checks[1];
    assert_eq!(c.status, CheckStatus::Fail); assert!(c.value > 0.0);
    assert_eq!(kind_name(&s.witness_events, c.witnesses[0][1]), "rejected");
}
#[test] #[ignore] fn find_undersell_seed() {
    for n in 1u64..=1000 { let seed = format!("{n:016x}");
        let s = summary(&run(&undersell_request(&seed)));
        if s.checks[1].value > 0.0 { println!("UNDERSELL_SEED = {seed} (undersold {}, oversold {})", s.checks[1].value, s.checks[0].value); return; } }
    panic!("no seed in 1..=1000 undersells");
}
```

  `tests/analytic.rs`:

```rust
/// select_for_update, one hot row, saturating load: commit rate ≈ 1 / E[lock hold],
/// E[hold] = E[stmt] (SELECT FOR UPDATE) + E[app] + E[stmt] (UPDATE) + E[stmt] (INSERT) + E[commit].
#[test] fn select_for_update_commit_rate_matches_lock_hold() {
    let (stmt, app, commit) = (json!({"kind":"exponential","mean_ns":500_000}), json!({"kind":"exponential","mean_ns":2_000_000}), json!({"kind":"exponential","mean_ns":1_000_000}));
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(2)); set(&mut d, "/boxes/1/threads_per_replica", json!(8)); set(&mut d, "/boxes/1/pool_size", json!(10));
    set(&mut d, "/boxes/1/app_time", app.clone()); set(&mut d, "/boxes/1/db_timeout_ms", json!(600_000));
    set(&mut d, "/boxes/2/stmt_time", stmt.clone()); set(&mut d, "/boxes/2/commit_time", commit.clone());
    let mut s = scenario(3000, 1_000_000, 1); set(&mut s, "/buyers/timeout_ms", json!(600_000));
    let r = run(&request(d, s, "000000000000002a", 600_000));
    let per_bucket: Vec<u64> = r.buckets.iter().map(|b| b.counters.get(r#"orders_confirmed_total{sku="sku-0"}"#).copied().unwrap_or(0)).collect();
    let last = per_bucket.iter().rposition(|&n| n > 0).unwrap();
    let interior = &per_bucket[1..last];                                  // drop the first and the last (partial) bucket
    let rate = interior.iter().sum::<u64>() as f64 / (interior.len() as f64 * 0.1);
    let hold_ns = 3.0 * mean_ns(&stmt) + mean_ns(&app) + mean_ns(&commit);
    let expected = 1e9 / hold_ns;                                          // 222.2 commits/s
    assert!((rate - expected).abs() / expected <= 0.10, "rate {rate:.1}/s vs {expected:.1}/s");
}
fn mean_ns(d: &Value) -> f64 { /* constant: ns; uniform: (min+max)/2; exponential: mean_ns; log_normal: median·libm::exp(σ²/2) */ }
```

  `tests/conformance.rs`: `#[test] fn conformance_vectors_hold()` loads `testdata/conformance/flashsale.json` and runs each case (its preset + patch, scenario, seed and duration). It asserts:
  - every `checks` entry's status, by `CheckId` serde name;
  - every `counters_gt0` id summed over buckets is > 0;
  - when `lost_update_witnesses` is true, `oversold` has ≥ 1 witness.

- [ ] **Step 3: Run** `cargo test --release -p failcraft-sim-flashsale --test presets --test analytic --test conformance`. Expected: everything passes except `naive_restore_can_undersell` and the undersell conformance case, which fail on the placeholder seed.
- [ ] **Step 4: Pin the undersell seed.**
  - Run `cargo test --release -p failcraft-sim-flashsale --test presets -- --ignored find_undersell_seed --nocapture`. Expected: a line `UNDERSELL_SEED = <16 hex>`.
  - Put that value into `UNDERSELL_SEED` and into the conformance case `seed`.
  - **If it panics:** raise `buyers.count` in `undersell-demo.json` to 800, then 1600 (window stays 8000 ms, `fail_prob` stays 0.2 per the brief), and rescan after each change. Record the final values in the scenario file and the report.
  - **If 1600 still finds none:** stop and report BLOCKED with the scan's maximum `undersold` and `oversold`. Do not weaken other tests.
- [ ] **Step 5: Run** `cargo test --release -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: all pass, with no warnings.
  - If `p4_conditional_update_passes_every_check` fails only on `fairness` (warn), report the value. Do not loosen the test; it signals a FIFO bug.
  - If `analytic` misses by > 10%, check that the lock holder never waits for the CPU, and that waiters block in the lock queue before any CPU use.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Registry, wasm, goldens (both hashes) and browser replay

**Files:**
- Modify:
  - `engine/registry/Cargo.toml` (dep `failcraft-sim-flashsale = { path = "../../sims/flashsale/model" }`)
  - `engine/registry/src/lib.rs` (one `SIMS` row; tests)
  - `packages/engine-wasm/test/determinism.test.ts`
  - `sims/flashsale/model/tests/presets.rs` (golden guard and skeleton writer)
  - `Cargo.lock` (written by the first plain cargo command after the dep is added)
- Create: `testdata/goldens/flashsale-presets.json`

**Interfaces:**
- Consumes:
  - `failcraft_sim_flashsale::{SIM_ID, build}`, with Task 6's signature `build(req, opts, engine_version)`;
  - the registry's `Build` type and its central option check (Task 0);
  - the landed golden runner `engine/registry/tests/golden.rs` and `make goldens`;
  - the generic runner;
  - `goldens` and `toyCase` in the wasm test (Task 0).
- Produces:
  - `sims()` lists `"toy.single-queue"` and `"flashsale"`, in that order. Registering is one new `SIMS` row: `(failcraft_sim_flashsale::SIM_ID, |req, opts| Ok(Box::new(failcraft_sim_flashsale::build(req, opts, ENGINE_VERSION)?)))`. There is no dispatch arm: `create_runner` finds the row by id.
  - The golden file has 4 cases, named `preset-<file stem>-seed42`: `preset-01-naive-rmw-seed42` through `preset-04-conditional-update-seed42`.
    - Each request is `{schema_version:1, sim:"flashsale", engine:"exact", seed:"000000000000002a", duration_ms:60000, params:{design:<preset file>, scenario:<alibaba-2012-mini>}, options:{bucket_ms:100, max_events:50000000}}`.
    - The skeleton holds only `name` and `request`. `make goldens` adds `engine_version`, `events_processed`, `output_hash` and `result_hash`.

- [ ] **Step 1: Write the failing tests.**
  - Registry unit tests in `engine/registry/src/lib.rs`. Add these two:

```rust
#[test] fn sims_lists_flashsale() { assert!(sims().contains(&"flashsale")); }
#[test] fn flashsale_errors_name_the_box() {
    let bad = include_str!("../../../testdata/goldens/flashsale-presets.json");     // first case, mutated
    let mut v: serde_json::Value = serde_json::from_str(bad).unwrap();
    let mut req = v["cases"][0]["request"].take(); req["params"]["design"]["boxes"][2]["replicas"] = 0.into();
    assert_eq!(create_runner(&req.to_string()).err().unwrap(), "checkout: replicas must be > 0");
}
```

  - Rewrite the existing `every_sim_in_the_table_builds`. It runs `VALID.replace("toy.single-queue", id)`, which feeds toy params to every sim, so it fails once flashsale is registered. The new version, for each id in `sims()`:
    1. takes the `request` of the first case whose `request.sim` is that id, across `testdata/goldens/*.json` (dir `concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/goldens")`), and panics with `"<id>: no golden case"` if there is none;
    2. sets its `duration_ms` to 1000;
    3. runs it to `Done` and asserts that no updates follow, as the test does now.
  - `sims/flashsale/model/tests/presets.rs`:
    - `golden_requests_match_preset_files`: each golden case's `params` must equal the composed preset + default scenario JSON. This guards against drift.
    - `#[ignore] write_golden_skeleton`: writes the 4-case file with `name` and `request` only, using `serde_json::to_string_pretty` plus a trailing newline.
  - Append to `packages/engine-wasm/test/determinism.test.ts`:

```ts
test("engine_info lists flashsale", () => {
  expect(JSON.parse(engine_info()).sims).toContain("flashsale");
});
test("invalid flashsale design throws and the instance stays usable", () => {
  const flash = goldens.find((c) => c.request.sim === "flashsale");
  if (!flash) throw new Error("no flashsale golden case");
  const bad = structuredClone(flash.request) as { params: { design: { boxes: Record<string, unknown>[] } } };
  bad.params.design.boxes[3].strategy = { kind: "lua_reservation" };
  expect(() => new Runner(JSON.stringify(bad))).toThrow(/invalid params/);
  expect(run(flash.request).result_hash).toBe(flash.result_hash);
});
```

- [ ] **Step 2: Run** `cargo test -p failcraft-registry`. Expected: FAIL. It does not compile, because the golden file that `include_str!` needs is missing, and `flashsale` is not registered.
- [ ] **Step 3: Implement** the dep and the `SIMS` row, then generate the goldens:
  - Run `cargo test -p failcraft-sim-flashsale --test presets -- --ignored write_golden_skeleton`. This plain cargo run also writes `Cargo.lock`.
  - Run `PATH=/opt/homebrew/bin:$PATH make goldens`.
  - Check that a second run reproduces the hashes: `cp testdata/goldens/flashsale-presets.json "${TMPDIR:-/tmp}/flashsale-presets.first.json" && PATH=/opt/homebrew/bin:$PATH make goldens && cmp testdata/goldens/flashsale-presets.json "${TMPDIR:-/tmp}/flashsale-presets.first.json"`. Expected: no output (identical).
  - Toy golden hashes must stay unchanged (`13688cdacbcc321f` / `a022745da7b4d9e9`).
- [ ] **Step 4: Verify.**
  - Run `cargo clippy --workspace --all-targets -- -D warnings`. Expected: no warnings.
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check testdata/goldens packages/engine-wasm`. Expected: exit 0.
  - Run `PATH=/opt/homebrew/bin:$PATH make test`, then `PATH=/opt/homebrew/bin:$PATH make e2e`. Expected:
    - every Rust, wasm (Node) and client golden test passes for all files, including the 4 flashsale cases with both hashes;
    - Playwright replays every golden through `/lab/run/` on chromium, firefox and webkit, with identical `result-hash` and `output-hash`;
    - `gzip -c packages/engine-wasm/pkg/*.wasm | wc -c` is < 1,500,000.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Performance smoke, docs, full CI

**Files:**
- Create: `sims/flashsale/model/tests/perf.rs`
- Modify:
  - `Makefile` (target `perf`; add `perf` to `.PHONY`)
  - `CONTRIBUTING.md` (repo map: `sims/flashsale/model/`, `testdata/flashsale/`, `testdata/conformance/`; a "Commands" row for `make perf`)

**Interfaces:**
- Consumes: `request`, `run`, `preset`, `scenario_file` (`tests/common`).
- Produces: `make perf` = `cargo test --release --locked -p failcraft-sim-flashsale --test perf -- --ignored --nocapture`.

- [ ] **Step 1: Write the test** `tests/perf.rs`:

```rust
#[test] #[ignore] fn default_scenario_under_one_second() {
    let req = request(preset("04-conditional-update"), scenario_file("alibaba-2012-mini"), "000000000000002a", 60_000);
    let t = std::time::Instant::now(); let r = run(&req); let el = t.elapsed();
    println!("default scenario: {} events in {el:?}", r.summary.events_processed);
    assert!(el < std::time::Duration::from_secs(1), "{el:?}");
}
```

- [ ] **Step 2: Add** the `perf` target and its `.PHONY` entry to the `Makefile`, then run `make perf`. Expected: PASS, with the elapsed time printed. Record it in the report as the P2 perf baseline.
- [ ] **Step 3: Update** `CONTRIBUTING.md` as listed.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0 (fmt, clippy, schema-check, tests, typecheck, lint, e2e on 3 browsers).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Self-review notes

**Spec coverage:**

| Spec / brief area | Covered by |
|---|---|
| §7.1 entities | Buyers, SKUs, orders, payments, idempotency keys: Tasks 4, 6, 8, 9. Reservations/TTL → P2b (D4 bridges via `payment_window_ms`) |
| §7.2 presets 1–4 | Task 12; stories → P4 |
| §7.3 boxes (P2a subset) | Buyers (think time, double-clicks, retry policies), LB (round robin, least-conn, p2c), checkout (strategy from the store, idempotency, per-user limit, pool, timeouts, retries), Postgres (RC re-check vs RR/SERIALIZABLE 40001, `FOR UPDATE`, `max_connections`, hot-row lock queue), payment (simple): Tasks 3, 6–9. "The strategy lives on the stock store": Task 1 schema |
| §7.4 controls | Stock, SKUs, per-user limit, buyer count, arrival, retry policy, payment latency/failure vs hold window, idempotency: Tasks 1, 6–9. Bots, faults, cache-stampede → P2c/P2b |
| §7.5 six checks + exact witnesses | Task 10; qualitative proof in Task 12 |
| §7.7 typed roles, capability matrix, role-checked links | Task 3 |
| §8.3 contract | Manifest/registry (Task 13), schema + TS (Tasks 1–2), presets/scenarios (Task 12), checks (Task 10), metric definitions (Task 11). UI metadata/real bundle/content → P3/P6/P4 |
| §8.4 exact engine | Integer time, keyed streams, CRN, libm, per-entity state machines, bounded retention (100 witnesses, 256-event ring): Tasks 6–10 |
| §8.4 goldens and determinism across targets | Task 13 |
| §8.4 perf smoke | Task 14 |
| §9 quality | Unit, analytic and determinism tests; conformance vectors (Task 12) |

**Type consistency:** checked by name across tasks:

- `parse_and_validate` (returns `(FlashSaleParams, Topology)`), `Topology`, `Target`, `build(req, opts, engine_version)`, `FlashSale`, `Event`
- `StockView`, `OutcomeCounts`, `PaymentView`, `backoff_ns`
- `Ev`, `EvKind`, `Snapshot` (Task 4), `FlashSale::emit` (Task 6) → `Truth::{new, emit, lost_update, sold_out, undersold_count}` (Task 10), `build_summary`, `WITNESS_CAP`
- `Handles::register`, `Run`, `try_build`, `tiny`, `scenario`, `with_pay`, `late_capture_run`, `double_click_run`, `preset`, `scenario_file`, `summary`, `kind_name`
- Box indices in `tiny()` are `[buyers, checkout, pg]` (+ `pay` from `with_pay`). Preset files are `[buyers, lb, checkout, pg, pay]`.
- Registry: `sims() -> Vec<&'static str>`, `create_runner`, `SIMS` rows of `Build = fn(&RunRequest, EngineOptions) -> …` (Task 0).

**Rulings to surface:**

- D3 adds `BuyersSpec.timeout_ms`.
- D4 gives `payment_window_ms` P2a semantics.
- D6 models SERIALIZABLE as RR.
- D7 leaves compensating transactions uncapped.
- D9 makes `unique_constraint` require limit 1.
- D11 says fairness never fails.
- The LB-chain depth is ≤ 4: Task 3 validates it and Task 4 sizes `lb_path`.
- The carried P1 items R20, R21 and R23 land in Task 0. Every sim builds with `build(req, opts, engine_version)` from options that the registry has already validated.
- The pre-flight rulings (P2a-9 onward) are recorded in the ledger.
