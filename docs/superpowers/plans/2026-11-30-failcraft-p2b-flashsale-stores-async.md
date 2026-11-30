# Failcraft P2b: FlashSale Stores and Async (Exact Engine) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extend sim `"flashsale"` so the exact engine models every P2b stock store and async box: MySQL, distributed SQL, NoSQL, PgBouncer-style poolers, read replicas, Valkey/Redis/Memcached, queues (Kafka, RabbitMQ, NATS, Redis Streams, SQS) with workers, the outbox relay, the reconciler, reservation TTL with an expiry job, lock strategies, group commit, row-per-unit, bucketed stock and full fakepay semantics. Presets 05–08, goldens, conformance vectors and workspace support ship with it.

**Architecture:**

- The schema grows by appending (new `BoxConfig` variants, `StockStrategy` variants, `Role` variants, optional fields with P2a-preserving defaults). It never rewrites a P2a type, so every P2a request and golden stays valid and byte-identical (D1).
- Validation adds the new kinds to the role table and the capability matrix and resolves one stock store and one order store per design (D2). A temporary `MODELLED` gate rejects kinds whose task has not landed yet, so the crate is always shippable.
- The SQL pipeline (`postgres.rs`) becomes `sql/` with a row table that has one layout per SKU (single row, one row per unit, buckets), lock modes and per-flavor rules. Truth is generalized from "orders created" to **claims** (D3). Key-value, queue, worker, outbox, expiry, reconciler and payment logic each get their own module. They talk to the request flow through the existing `Effect` queue and their own `Event` variants.
- The fakepay provider is one pure state machine (`fakepay.rs`). The model drives it with draws from its stream. The conformance test drives it with a Go-compatible PCG, so `testdata/conformance/fakepay.json` passes in Rust exactly as it does in Go.
- The workspace learns the new kinds through `@failcraft/sim-flashsale-ui` (catalogue, hints, capabilities, roles, validation mirror, presets, node lines, event views). `apps/web` gets a link-role picker and makes presets 05–08 available.

**Tech Stack:** Rust 1.99.1 (edition 2024), serde + schemars 1.2, `libm`, `hdrhistogram` (already locked; P2b adds no crates). TypeScript 5.9, Vitest 5, Playwright 1.65, `@cfworker/json-schema` 4. Node 26. Go is used only to print reference PCG values (Task 15); no Go code changes.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §7.1–7.5 and §7.7, with §8.3, §8.4 and §9. **Roadmap:** [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md) (row P2b). **Conventions and the landed P2a design:** [`2026-11-29-failcraft-p2a-flashsale-core.md`](2026-11-29-failcraft-p2a-flashsale-core.md) (D1–D16), [`2026-11-29-failcraft-p2a-architecture-brief.md`](2026-11-29-failcraft-p2a-architecture-brief.md). **Binding rulings:** `.superpowers/sdd/2026-11-29-failcraft-p2a-flashsale-core/progress.md` (P2a-1…P2a-34), `…-p3a-workspace/progress.md` (P3a-1…P3a-11), `…-p6a-real-mode-core/progress.md` (P6a-1…P6a-32), `.superpowers/sdd/lanes.md` (C1–C5, S1). **Research:** `docs/research/2026-11-29-tech-data.md`, `…-tech-messaging.md`, `…-research-notes.md`.

**Out of scope.** Each item names where it lands. The schema takes them later as new variants or optional fields, never as rewrites.

- **P2c (edge and faults):**
  - every fault kind except `failover` of a `cache_kv`;
  - Postgres/MySQL failover losing async commits, broker failover, key eviction, payment outage windows;
  - the producer-retry features that only faults make observable: Kafka idempotent producer and transactions, RabbitMQ publisher confirms, NATS dedup window;
  - cache-aside stampede protection (the `cache` role), CDN, WAF, rate limiter, waiting room, lottery, bots.
- **P2d:** Kubernetes boxes.
- **P5:** flow-engine models of the P2b boxes.
- **P6c:** real mode for presets 05–08 and the P2b boxes. Until then, P6a's `Unsupported()` labels these kinds "simulation only", and P6a's payment renderer ignores the new payment knobs.
- **P9:** the Order saga box (Temporal). Task 26 removes its `available_from: "P2b"` (ruling C3 prose), because no P2b task models it.
- **Not modelled (ponytail):**
  - Postgres SSI (P2a-3 stands);
  - multi-SKU buyers (buyers still buy SKU 0; the row table supports any SKU);
  - Shopify's refilled unit pool (all unit rows exist from the start);
  - the Valkey election window (failover is instantaneous).

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** prefix every pnpm/node/npx/make command that touches JS with `PATH=/opt/homebrew/bin:$PATH` (Node 26). Keep `pnpm-workspace.yaml` `allowBuilds: esbuild: false`. An RTK hook may rewrite plain `pnpm lint`: use `make` targets or `rtk bypass pnpm lint`.
- **Cloud and Kubernetes:** never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d`, `minikube` or any cloud CLI against the owner's contexts. Never read or modify `~/.kube/`, `KUBECONFIG` or `~/.config/gcloud/`. P2b has no Kubernetes work. Any future Kubernetes step must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/`, never `~/.kube`. If a step seems to need cluster or cloud access, stop and report BLOCKED.
- **Subagents:** implementers and reviewers dispatch no subagents.
- **License:** Apache-2.0. P2b adds no crates and no npm packages. `Cargo.lock` and `pnpm-lock.yaml` stay unchanged, so every cargo command uses `--locked`.
- **Formatting:** before reporting, run `cargo fmt -p <each crate you touched>` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the JS/TS/JSON paths you touched>`, scoped to your own paths (P2a-22). Hand-written `testdata/**/*.json` is biome-formatted.
- **Determinism:** the same request and engine version give an identical `result_hash` and `output_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit.
  - Virtual time is `u64` ns.
  - Use `libm` for transcendental maths.
  - Never iterate a `HashMap`/`HashSet` in engine logic.
  - Every random draw comes from a keyed stream that one entity owns (`ctx.stream("box/{id}/<what>")`, taken in `init`).
  - No `f64` time.
- **Hot path:** `Model::handle` allocates nothing per event beyond amortized growth of `Vec`/`VecDeque`s reserved in `init` (P2a's `reserve(n)` pattern). There is no `String`/`format!` after `init`. Metric handles are registered in `init`.
- **Inputs:** every new input type has `#[serde(deny_unknown_fields)]`. Field-less variants of tagged enums are `{}` structs (P2a-26). Output types stay lenient. `u64` JSON fields stay ≤ 2^53 − 1.
- **Errors:** invalid designs, scenarios and requests return `Err(String)` naming the box id (or `scenario:` / `design:`), never a panic.
- **Common random numbers:** buyer arrivals and buyer behaviour depend only on seed + scenario (P2a D2). New system draws use box-keyed streams.
- **Goldens:** existing goldens change only with a documented reason in the report. P2b's rule is stronger: P2a's goldens (`testdata/goldens/flashsale-presets.json`, `toy-*.json`) must stay **byte-identical** in every task (D1). No engine version bump (P2a-34). Only Task 23 runs `make goldens`, and only to fill the new file. Every other task runs the comparing test `cargo test --locked -p failcraft-registry --test golden`.
- **Clippy:** Tasks 3–22 run `cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`, because a task may define an item that the next task first reads (P2a-16). Tasks 23–27 run strict `-D warnings`.

## Review Focus

These are the five inputs most likely to break things for a user that no feature test would naturally cover. Each has a pinned test in the owning task.

1. **Hostile or contradictory async designs from a share link:**
   - a worker with no queue, two stock stores, a pooler fronting the wrong engine, `probes > buckets`, a failover fault on Postgres;
   - `partitions: 0`, a checkout that publishes both directly and through an outbox.

   Each must give one clear error naming the box, never a panic, hang or wasm trap. Tests: Task 3 `rejects_invalid_p2b_designs`, Task 23 wasm `invalid p2b design throws and the instance stays usable`.
2. **Async loops that never drain.** Examples: a poison message on a Kafka consumer group (infinite redelivery), compensation retries against a store that keeps refusing, periodic reconciler and expiry timers. The run must stop at `duration_ms` (or report `truncated` at `max_events`) with the backlog visible in metrics, never spin at one instant. Tests: Task 19 `poison_on_kafka_group_blocks_partition_until_duration`, Task 22 `periodic_jobs_stop_at_duration`.
3. **Crash and redelivery duplicates.** A worker crashing after its commit but before its ack must duplicate orders with a non-idempotent consumer (a `duplicate_orders` failure with witnesses) and never with an idempotent one. Test: Task 18 `crash_after_commit_duplicates_only_without_idempotency`.
4. **Degenerate failover inputs:** failover before any write, after the run ends, twice, or with zero replication lag. Lost writes must be exactly the writes not yet applied (0 at zero lag), and nothing may panic. Test: Task 14 `failover_edge_cases`.
5. **Runs cut off with async work in flight:** unconsumed messages, unsent outbox rows, pending or in-flight payments, unexpired holds. Checks must judge only settled state, with no false `payment_order_match` and no false `oversold`. Test: Task 23 `cut_off_async_run_judges_only_settled_state`.

A sixth case, a pooler whose `pool_size` exceeds the store's `max_connections`, must surface `too_many_clients` and still finish. Test: Task 11 `pooler_beyond_max_connections_surfaces_and_finishes`.

## Landed code this plan extends (read 2026-11-30)

Every task uses these names. Each line was checked against the working tree.

| Area | Landed shape |
|---|---|
| Schema module | `schema/src/flashsale/{mod.rs,design.rs,scenario.rs,output.rs,real.rs}`, re-exported at the crate root. `BoxSpec { id, #[serde(flatten)] config: BoxConfig }`; `BoxConfig` is tagged `kind` with variants `Buyers {}`, `LoadBalancer { algorithm }`, `Checkout(CheckoutConfig)`, `Postgres(PostgresConfig)` and `Payment(PaymentConfig)`. `StockStrategy` variants: `NaiveRmw {}`, `SelectForUpdate {}`, `Optimistic { max_retries }`, `ConditionalUpdate {}`. `Role { Http, StockStore, PaymentProvider }`. `Check` carries `estimate: bool` (PD3). `Sku.per_user_limit` is `skip_serializing_if = "Option::is_none"` |
| Validation | `sims/flashsale/model/src/validate.rs` (536 lines). Private `Kind`, `ROLE_TABLE: &[(Kind, Role, Kind)]`, `pub CAPABILITIES: &[Capability]` (`pub strategies`, `pub isolations`, `kind_name()`). `Topology { buyers, checkouts: Vec<CheckoutTopo>, stores: Vec<(usize, PostgresConfig)>, payments: Vec<(usize, PaymentConfig)>, lbs, front: Target, box_ids }`, and `CheckoutTopo { box_ix, cfg, store, payment }`. The current rule "design: at most one postgres box in P2a" goes away in Task 3 |
| SQL pipeline | `src/postgres.rs` (787 lines). `const SKU: usize = 0` drives every row access. Programs are `&'static [Step]` per `(StockStrategy, TxnKind)`; `Effect { App, Done, TooManyClients, Replay }`; `End { Committed(Outcome), Aborted(AbortReason) }`; `Db { stores: Vec<Store>, rows: Vec<Row>, locks: Vec<RowLock>, skus: Vec<SkuTruth>, commit_seq, stmt_seq, txns: Slab<Txn> }`. Truth moves at commit (P2a D10) |
| Entities | `src/entities.rs`: `Slab<T>`, `Ev`, `EvKind` (mirrors `DomainEventKind` with `u16` sku), `Outcome { Ok, SoldOut, PaymentFailed, LimitExceeded, Error }`, `Idem`, `Buyer`, `Attempt` (has `phase: TxnKind`, `pay_failed`), `TxnKind { Purchase, Confirm, Restore }`, `Txn`, `OrderStatus { Uncommitted, Pending, Confirmed, Cancelled, Aborted }`, `Order` (`key = buyer`, `captures: u8`, `capture_ev`) |
| Model | `src/model.rs` (1066 lines). `Event` has 12 variants with `trace_key` kinds 0–11. `FlashSale::{new, stock_view, buyer_plans, replica_requests}`, plus `pub use model::{Event, FlashSale, OutcomeCounts, PaymentView, PlannedBuyer, ScheduledBuyer, StockView, backoff_ns, buyer_schedule}`. Payment is inline: `start_payment` draws `unit_f64 < fail_prob`, then latency, from `box/{id}/pay` |
| Checks | `src/checks.rs`: `evaluate(&CheckFacts) -> Vec<Check>` (PD2, shared with real mode). `OrderFacts { buyer, key, sku, status, needs_payment, created, captures, first_capture }`, all `deny_unknown_fields`. `WITNESS_CAP = 100` |
| Metrics | `src/metrics.rs`: `Handles::register(ctx, topo, sku_ids)`. `ERROR_CODES = ["40001","timeout","too_many_clients","unique_violation"]`, `PAYMENT = ["captured","failed","timeout"]` and six buyer outcomes. Gauges are set to 0 at registration, so **a new gauge changes `output_hash`** |
| Real mode | `src/real.rs` builds `OrderFacts` from `RealRunInput` (P6a). P6a's Go CLI (`cli/internal/flashsale/design.go`) labels unknown kinds "box X: kind K has no real-mode implementation yet (simulation only)" |
| Tests | `tests/common/mod.rs`: `try_build`, `run -> Run { engine, summary, counters, buckets }`, `request(design, scenario, seed, duration_ms)`, `tiny(strategy, isolation)` (boxes `[buyers, checkout, pg]`), `scenario(count, stock, window_ms)`, `base_design`, `base_scenario`, `set(v, ptr, x)`, `with_pay`, `preset(name)`, `scenario_file(name)`, `summary(&Run)`, `kind_name(events, id)`, `testdata(rel)` |
| Goldens | `testdata/goldens/flashsale-presets.json`: 6 cases (presets 01–04, 01 at RR, undersell demo seed `000000000000016b`). The runner (`engine/registry/tests/golden.rs`), wasm, client and `/lab/run/` e2e pick up every `testdata/goldens/*.json`. `make goldens` rewrites **every** file |
| Conformance | `testdata/conformance/flashsale.json` (format A8: `version`, top-level `seed`/`duration_ms`/`scenario`, cases with `preset`, `patch` on the design, `expect.checks`, `counters_gt0`, `lost_update_witnesses`). P6a's real-infra test replays this file, so **P2b never adds cases to it**. `testdata/conformance/fakepay.json` has 7 cases, and P6a states "P2b's Rust model must pass the same file" |
| Go fakepay | `services/internal/fakepay/fakepay.go`. The outcome uses `rand.New(rand.NewPCG(seed, fnv64a(key)))`, drawing the latency first, then `u1` (error), `u2` (decline), `u3` (unknown). Constant latency draws nothing. The checkout's key is `order-<id>` |
| UI package | `sims/flashsale/ui/src/`: `catalogue.ts` (`CATALOGUE: Record<BoxKind, KindMeta>`, categories `Traffic`/`Services`/`Data`), `hints.ts` (`BOX_HINTS: Record<BoxKind, …>`), `capabilities.ts` (`STORE_CAPABILITIES`, keyed by kind), `roles.ts` (`ROLE_TABLE`, `inferRole`, `canConnect`, test "each (from, to) kind pair has at most one role"), `validate.ts` (graph mirror; value rules stay engine-only, P3a-8), `presets.ts` (`PRESETS` 01–04, `boxDefaults` from preset 04, `SCENARIOS`), `metrics.ts` (`nodeLines` exhaustive over `BoxSpec`), `results.ts` (`eventView` exhaustive over `DomainEventKind`). `test/validation-vectors.json` has 13 cases, replayed against TS and wasm |
| Web | `apps/web/lib/content/presets.ts` lists 10 presets, 05–08 `available: false`. The inspector (`components/workspace/inspector/`) renders schema fields: `Dist`, string enums, `kind`-tagged unions, objects, numbers (nullable), booleans. It cannot render arrays or `Option<object>`. `filterOptions` filters `strategy`/`isolation` by kind |
| Content | `sims/flashsale/content/boxes/*.mdx`. These kinds have `available_from: "P2b"`: `cache_kv`, `connection_pooler`, `distributed_sql`, `mysql`, `nosql`, `order_saga`, `outbox_relay`, `queue_stream`, `reconciler`, `reservation_expiry`, `worker`. Their H2 "Settings" says "Planned: …" (C3). Kind names follow these file stems |

## Design decisions this plan fixes

**D1. Golden neutrality.**

- Every new field defaults to P2a behaviour, is omitted from JSON at its default (`skip_serializing_if`), and draws nothing at its default.
- New boxes take their own keyed streams, so existing streams are untouched.
- New `Event` variants are scheduled only for configured features.
- New **counters and histograms** may be registered for any box, because they appear in a bucket only when recorded.
- New **gauges** are registered and set only when their feature is configured.

Result: every P2a request keeps its exact `result_hash` and `output_hash`.

**D2. One stock table, one order table.**

- Every `stock_store` link in the design (checkout, worker, expiry, reconciler), resolved through any pooler, must reach the **same** box: the stock store.
- Orders live in the stock store when it is SQL (`postgres`, `mysql`, `distributed_sql`) or `nosql`. With a `cache_kv` stock store, orders live in the one SQL box that every `order_store` link reaches: the order store.
- Unused store boxes are allowed and ignored. This replaces P2a's "at most one postgres box".

**D3. Truth is claims.** P2a D10 generalizes to `true_remaining = initial − live claims`.

- A **claim** is a unit held for a live purchase attempt. It is created at the instant the stock decision commits:
  - an SQL purchase commit;
  - a group-commit batch commit;
  - a Lua or `DECR` command's execution;
  - a NoSQL conditional write's application.
- A claim is released when its attempt abandons it: a restore commits, the expiry job cancels the hold, or a kv-stock attempt gives up after its order write failed. On a give-up, truth moves even if the compensating `INCR` never lands; that gap **is** drift.
- A decrement applied for no live attempt (a timed-out Cassandra CAS that applies later) is never a claim.
- Truth may go negative (Memcached's clamp).
- For P2a's strategies, claims are exactly P2a's order commits and restores, so the P2a numbers are unchanged.
- The undersold rule is unchanged: a sold-out decision is false iff truth was > 0 at the instant its deciding read observed the stock.

**D4. MySQL (InnoDB 9.7 LTS).**

| Isolation | Plain `Read` | Locking statements (`ReadForUpdate`, every `Update*`) | Conflicts |
|---|---|---|---|
| `read_committed` | latest committed, per statement | latest committed | none (FIFO row lock); **no gap locks** |
| `repeatable_read` (MySQL default) | the txn snapshot (first statement) | latest committed ("current read") | **never 40001**: naive RMW silently loses updates |
| `serializable` | `FOR SHARE`: an S lock on the row, then a current read | X lock | an S→X upgrade waits while another txn holds S; if a holder it waits for is itself waiting to upgrade on that row, the **requester** is the deadlock victim |

- **Gap locks** (RR and SERIALIZABLE only) come from the new `per_user_limit_check: "locking_read"`:
  - The count runs as `SELECT … FOR UPDATE` on the buyer's orders. When the buyer has no live order, it takes a **gap lock** on that buyer. Gap locks never conflict with each other.
  - `InsertOrder` needs an insert-intention lock. It waits while another txn holds a gap lock on the same buyer.
  - If that holder is itself waiting to insert for that buyer, the requester is the deadlock victim. This is the classic double-click deadlock.
  - On Postgres, and on MySQL `read_committed`, `locking_read` takes no gap lock and is as racy as `naive`.
- **Deadlock detection** (`deadlock_detect: true`):
  - A lock request that must wait first holds a store core for `deadlock_check_ns × (txns already waiting on that lock)` ns.
  - If ≥ 200 txns already wait on the lock, the request is treated as a deadlock (InnoDB's `LOCK_MAX_DEPTH_IN_DEADLOCK_CHECK = 200`).
  - With `deadlock_detect: false` there is no check cost and no 200 rule. A wait ends at `min(db_timeout_ms, lock_wait_timeout_ms)` with `timeout`.
- **Victims** abort with the new `AbortReason::Deadlock` (metric code `deadlock`). The checkout retries them exactly like `40001` (same `db_error` path and policy).
- `deadlock_check_ns` is a model parameter **(proposal; P7 calibrates it)**. The swap default is 1000.

**D5. Row per unit (`row_per_unit { on_empty }`).**

- Every unit of a SKU is its own row, ids `0..stock` (validation caps the stock at 1,000,000 per SKU with this strategy).
- Purchase program: `[CountUserOrders, ClaimSkipLocked, App, MarkReserved, InsertOrder, Commit]`.
- `ClaimSkipLocked` (`SELECT id … WHERE status='free' ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED`) takes the lowest free unit whose row lock is free, with no wait.
- When no free unit is unlocked:
  - `sold_out`: the txn skips to `Commit` as sold out. A free unit locked by an in-flight txn still counts in truth, so this can be a false sold-out at the tail.
  - `wait_locked`: if some free unit is locked by another txn, wait FIFO on the lowest such unit's lock, and re-run the select when the lock is granted. If none is locked: sold out.
- Restore and expiry set the order's unit back to free, which locks only that row.
- PG RR: a granted unit changed since the snapshot → 40001 (P2a `rr_conflict`, per row). MySQL RR: current read.
- `MarkReserved` writes the unit's status. Truth follows D3 (the claim is at commit).

**D6. Bucketed stock (`bucketed { buckets, probes }`).**

- Bucket `i` holds `stock / buckets` units, plus 1 when `i < stock % buckets`.
- A purchase draws its start bucket `b0 = next_u64 % buckets` from `box/{store}/bucket` (a system draw), then runs `UpdateDecrementIf` on `b0, b0+1, …` (mod `buckets`) for up to `probes` buckets. Each probe is its own statement with its own row lock.
- All probes empty → sold out. Truth is per SKU, so a sold-out while other buckets still hold units is a false sold-out, with witness `[last probe's read, rejected]`.
- Validation: `1 ≤ probes ≤ buckets ≤ 1024`.
- A restore increments the order's own bucket.

**D7. Group commit (`group_commit { max_batch, max_wait_us }`).** This is a single coalescing writer per SKU: AliSQL's hot-row group update does it inside MySQL, and an app-level writer does the same in front of any SQL store.

- The purchase program is `[CountUserOrders, App, GroupDecrement]`. `GroupDecrement` parks the txn, with its connection held, in the SKU's FIFO batch queue. A queued member whose `db_timeout_ms` passes leaves with `timeout`.
- When the writer is idle and the queue is not empty, it opens a window of `max_wait_us` from the first member's arrival. It closes early at `max_batch` members.
- The writer then takes the SKU row lock (FIFO with restores), runs one statement (`stmt_time` on a core) and one commit (`commit_time` on a core).
- At the batch commit, members are judged in FIFO order:
  1. per-user unique violators get `unique_violation`;
  2. the first `min(remaining, row value)` members each get an order and a claim;
  3. the rest get `sold_out`.
- Events: one `Read` + one `Write` for the batch, then each member's `OrderCreated` or `Rejected`, and `Commit`. Sold-out witnesses are `[batch read, rejected]`.
- Histogram `batch_size{box=<store>}` records each batch's size.

**D8. Distributed SQL.**

- The stock row(s) and orders map to nodes: row `r` to node `r % nodes`, and order `o` to node `o % nodes`. Each node has `cores_per_node` FIFO cores. A statement runs on its row's node.
- Every commit holds a core for `commit_time`, then waits `raft_rtt` (no core, row lock still held) before it becomes visible. One hot row therefore commits at most once per `stmt + commit + raft_rtt`: the hot Raft leader.
- `yugabyte`:
  - PG semantics, with wait-on-conflict as a FIFO row lock.
  - `read_committed` behaves as `repeatable_read` (40001) unless `read_committed_enabled: true` (`yb_enable_read_committed_isolation`).
  - `serializable` is modelled as RR (P2a-3).
- `tidb`:
  - pessimistic mode with MySQL RR semantics (D4 RR row: current reads, no 40001, naive RMW loses updates);
  - every transaction's first statement first waits for one timestamp from a single shared FIFO "PD" server (`tso_time`);
  - `serializable` is unsupported (capability matrix).

**D9. NoSQL.**

- Every write is its own operation: the `Commit` step costs nothing, and a write's effect commits when its statement completes.
- A failure after a decrement runs a compensating increment, retried without cap (P2a D7).
- Orders are items in the same store. `unique_constraint` is a conditional put on the buyer.
- `dynamodb`:
  - Each stock item has a token bucket of `item_wcu` writes/s (burst `item_wcu`, starting full). A write with no token fails at once with the new `throttled` (retryable by the checkout `retry` policy).
  - No row locks: an item's writes apply FIFO, each taking `op_time`.
  - Strategies: `naive_rmw` (GetItem, app, PutItem: lost updates), `optimistic` (version condition), `conditional_update` (`stock >= 1` condition) and `bucketed` (write sharding: the reason it exists).
- `cassandra_lwt`:
  - CAS operations on a row are serialized. Each costs `rounds × rtt`, plus one extra `rtt` for every other proposal queued on the row when it starts (ballot contention, super-linear).
  - A proposal that has not started within `cas_timeout_ms` returns the new `cas_timeout` (unknown outcome) to its client, but stays queued. It still applies when it reaches the head, if its condition holds. That applied decrement is never a claim (D3), so the unit leaks.

**D10. Connection pooler.**

- The checkout's pool connections open through the pooler's `max_client_conn` gate (`too_many_clients` when full) instead of the store's gate.
- `transaction` mode: each transaction takes a server connection from the pooler's FIFO pool at its first statement and returns it at commit or abort.
  - The pool holds `pool_size` connections, opened lazily through the store's `max_connections` gate.
  - The wait counts against `db_timeout_ms` (P2a's `PoolTimeout` path) and is recorded in `pool_wait_ns{box=<pooler>}`.
- `session` mode: a client connection keeps its first server connection for the whole run.
- `pin_prob`:
  - `proxysql` and `rds_proxy` only. Each transaction, with probability `pin_prob` (stream `box/{pooler}/pin`), pins its client connection to its server connection for the rest of the run, so multiplexing is lost.
  - `pgbouncer` requires `pin_prob = 0`, because it never pins (`SET` breaks instead).
- Flavor and upstream compatibility:

| Flavor | May front |
|---|---|
| `pgbouncer` | `postgres`, or `distributed_sql` with flavor `yugabyte` |
| `proxysql` | `mysql`, or `distributed_sql` with flavor `tidb` |
| `rds_proxy` | `postgres`, `mysql` |

- Gauges (only when a pooler exists): `server_connections{box}` and `client_connections{box}`.

**D11. Read replicas.**

- `replication: async { replicas, lag }` exists on `postgres`, `mysql` and `cache_kv`.
- Every stock-row change that commits schedules a `ReplicaApply` per replica at `max(commit + lag sample, that replica's previous apply time)`. Applies happen in order. Lag samples come from `box/{store}/replica/{r}`.
- The new checkout `stock_check`:
  - `replica`: before taking a pool connection, the attempt holds its thread for one `stmt_time` sample, then reads replica `rr % replicas` (round robin).
  - `primary`: the same, but it reads the latest committed row.
  - A value ≤ 0 answers `sold_out` with no transaction. It is a false sold-out iff truth > 0, with witness `[read (box = store), rejected]`.
- Gauge `replica_lag_ns{box=<store>}`: the commit-to-apply delay of replica 0's latest apply. It is registered only with replication.

**D12. Lock strategies** (strategies on the stock store, §7.3 "Locks").

- `redis_lock { ttl_ms, fencing }`: on an SQL stock store, with a checkout `lock_backend` link to a `cache_kv`.
  1. The attempt sends `SET lock:<sku> <attempt> NX PX ttl` (one kv command).
  2. A taken lock means: retry the `SET` after `backoff_ns(checkout.retry.backoff, n)`, at most `checkout.retry.max_attempts` times, then answer `error`.
  3. Holding the lock, it runs the naive RMW program (`Read, App, UpdateLiteral(-1), InsertOrder, Commit`).
  4. It releases with a compare-and-delete script.
  - The kv drops an expired lock at `acquire + ttl` (`LockExpire` event, `LockExpired` domain event). A GC pause (D22) longer than the TTL therefore lets a second holder in, and the two writers lose an update (oversell).
  - `fencing: true`: every acquisition gets a token (a kv counter). The stock `UPDATE` carries the token, and the store rejects a write whose token is below the highest token seen on the row (the new `fencing` abort; the checkout retries it like 40001).
- `advisory_lock { scope }`: `postgres` only.
  - A FIFO advisory lock per SKU, separate from the row lock. Program: `AdvisoryLock, Read, App, UpdateLiteral(-1), InsertOrder, Commit` (+ `AdvisoryUnlock` for `session`).
  - `transaction` scope releases at commit or abort. `session` scope releases at the unlock statement.
  - Behind a `transaction`-mode pooler, the session lock belongs to the **server connection** that ran it. The unlock is a new transaction that may get a different server connection. There it returns false, and the lock stays held for the rest of the run: every later acquirer waits until its `db_timeout_ms` (the PgBouncer advisory-lock leak).

**D13. Cache / KV (`cache_kv`, flavors `valkey`, `redis`, `memcached`).**

- Single-threaded: one FIFO server per box. A command takes `cmd_time`. A script (Lua) takes `script_time` and blocks every command behind it.
- `lua_reservation`: `if stock >= 1 then stock = stock − 1; return 1 else return 0` runs atomically. A reply of 1 creates the claim at execution.
- `kv_decr`:
  - `valkey`/`redis` `DECR` returns the new value. If it is < 0, the app sends `INCR` (a second command) and answers `sold_out`.
  - `memcached` `decr` clamps at 0 and returns `max(v − 1, 0)`. The app treats any result ≥ 0 as success, so at 0 every buyer "wins": oversell. "Got the last unit" and "sold out" look the same.
  - `memcached` supports only `kv_decr`.
- Order write with kv stock:
  - **Sync:** an `order_store` link. After the reply of 1, the checkout runs `InsertOrder [+ outbox row], Commit` on the order store. If that fails after `retry.max_attempts`, it releases the claim (D3) and sends a compensating script `INCR`, retried without cap.
  - **Async:** a `queue_producer` link (D17).
- Replication `async { replicas, lag }`: every write command replicates in order to each replica, as in D11.
- A `failover` fault at `t` (D21) promotes replica 0 at once:
  - The box's values revert to replica 0's applied values. Acked writes not yet applied are lost.
  - Their count goes in `failover_lost_writes_total{box}` and in a `Failover { lost }` domain event.
  - The other replicas re-sync to the new primary.
- Gauge `stock_drift{sku}` = store value − `true_remaining`. It is registered only when the stock store is a `cache_kv`. `SkuOutcome.cache_value` reports the kv's final value.

**D14. fakepay provider (`src/fakepay.rs`).** One state machine with the same rules as `services/internal/fakepay`:

- Per-key entries hold `{ req: (order, buyer, amount), done, status, code }`, kept in creation order.
- `pay(key, req)`:
  - existing entry with a different `req` → `400 idempotency_key_reuse`;
  - existing entry in flight → `409 concurrent_request`;
  - existing entry done → replay the stored reply, **500s included**;
  - new key → create the entry in flight.
- `complete(key, draws)`, in order:
  - `u1 < error_prob` → `500 failed`;
  - else `u2 < fail_prob` → `402 declined`;
  - else `200 captured`; if also `u3 < unknown_outcome_prob`, there is **no response** (the entry is still done and captured).
- `snapshot()` returns the done entries in creation order, plus the in-flight count.
- **Conformance draws:** `GoPcg::new(seed, fnv1a64(key))`, a bit-exact port of Go's `math/rand/v2` PCG-DXSM.
  - Latency first: `constant` draws nothing; any other kind seeds a `Xoshiro256PlusPlus` from one `next_u64` and samples it.
  - Then `u1`, `u2`, `u3` = `go_float64()` = `((next_u64() << 11) >> 11) as f64 / 2^53`.
  - u1–u3 therefore match Go exactly for `constant` and `uniform` latencies.
- **Model draws:** from `box/{id}/pay`, in P2a's order (`u_decline`, then the latency). Then:
  - `u_error` only if `error_prob > 0`;
  - `u_unknown` only if `unknown_outcome_prob > 0`;
  - the D15 flow draws only when their feature is on.

  The model keys entries by order id (a `Vec` index), with no strings.

**D15. Payment flows.**

| Provider reply | The caller (checkout when sync, worker when async) does |
|---|---|
| `200 captured` | the confirm txn (P2a) |
| `402 declined` | the restore txn (P2a) |
| `500` (stored) | retry with the same key per the new checkout/worker `payment_retry`; every retry replays the 500; exhausted → restore |
| `429` (`rate_limit_per_s` token bucket at the provider; never stored) | retry per `payment_retry`; exhausted → restore |
| no response (unknown) | at `timeout_ms`, retry the same key per `payment_retry` (the replay returns captured → confirm); exhausted → restore, leaving a capture on a cancelled order that only a refund settles |
| `pending` (`pending: on`, `u_pending < prob`) | keep the order pending; a sync checkout answers the buyer `pending` (a business outcome, no client retry); the final status appears at `settle` (declined with `settle_fail_prob`) and is learned by webhook (if on) or by status checks at `first_after_ms`, then every `interval_ms`, at most `max_checks`; never learned → the order stays pending for expiry or the reconciler |
| `capture: delayed` | the call only authorizes; confirm; then a capture call `after_ms` later; an authorization never captured voids itself after `auto_void_ms` (no money moved, so no refund is needed) |

- **Webhooks on:** each final status change sends `payment.<captured|declined|refunded>` to the caller box after a `delay` sample. A duplicate copy (with probability `duplicate_prob`) gets its own delay, so out-of-order arrival happens naturally.
- **Late authorization:** a declined payment becomes captured after `late_auth_delay`, with probability `late_auth_prob`, and sends `payment.captured`.
- **The handler** is a system attempt on the caller's thread and DB connection. It answers no buyer and skips the idempotency hook. Its status-guarded updates (`WHERE status = 'pending'`) make duplicates no-ops:
  - `captured` on a pending order → confirm;
  - `captured` on a cancelled or expired order → refund (a provider call, `PaymentRefunded` event);
  - `declined` on a pending order → restore.
- **Refunds** feed the checks: `OrderFacts.refunds` (serde default 0). A settled order is a `payment_order_match` mismatch iff:
  - it is cancelled and `captures > refunds`, or
  - it is confirmed and `captures − refunds == 0`, or
  - `captures − refunds > 1`.
- New buyer outcome `pending`: counter `requests_total{box=<buyers>,outcome="pending"}`.

**D16. Brokers (`queue_stream.broker`).** A message is `{ id, kind (OrderRequested | OrderCreated), order or claim, key }`.

- Publish takes `publish_time`, and the producer waits for the broker's ack. Delivery to a consumer takes `deliver_time`.
- Every redelivery happens at least 1 ms after its nack or lease expiry (a floor), so a zero `deliver_time` cannot spin at one instant.

| Broker | Redelivery | Flow control | Limits |
|---|---|---|---|
| `rabbitmq` | a crashed worker's unacked messages requeue at once (channel close); a nack requeues | `prefetch` unacked per consumer | after `delivery_limit` deliveries: dead-letter if `dead_letter`, else drop; ready messages ≥ `memory_alarm_msgs` block publishers until below |
| `nats` | not acked within `ack_wait_ms` of delivery → redelivered, **even to a slow but alive worker** | `max_ack_pending` across the consumer | after `max_deliver` deliveries it stops delivering (no DLQ) |
| `sqs` | not deleted within `visibility_timeout_ms` of receipt → visible again | none | after `max_receive_count` receives: DLQ if `dead_letter`, else keep redelivering |
| `kafka` | per-partition offsets: after a crash and the rebalance, consumption restarts at the last committed offset; `commit: before_process` loses the message in flight instead | a partition delivers one message at a time to its single owner | `consumer: group` has no limit, so a poison message blocks its partition forever (head-of-line); `consumer: share` locks each message for 30 s, and after 5 deliveries sends it to the DLQ (Kafka 4.4) |
| `redis_streams` | a crashed worker's PEL entries stay assigned; every live worker runs `XAUTOCLAIM` each `autoclaim_interval_ms` for entries idle > `autoclaim_idle_ms` | none | none (no DLQ; the PEL grows) |

- **Kafka partitions:** `key: sku` sends every message to partition `fnv1a64(sku id) % partitions` (the hot partition). `key: order` uses `order % partitions`.
- **Kafka rebalance** happens on a worker crash, a restart and the initial join. `classic` stops every partition for `rebalance_ms`. `consumer` (KIP-848) pauses only the reassigned partitions.
- **Assignment** is range assignment in worker-replica order.

**D17. Async order paths.** A checkout has one of three paths:

- **Sync:** no `queue_producer` and no outbox relay on its order store. This is P2a.
- **Direct:** a `queue_producer` link. The checkout makes the stock decision (an SQL purchase **without** `InsertOrder`, or a kv reservation), publishes `OrderRequested`, and answers `ok` on the broker ack. The worker inserts the order.
- **Outbox:** an `outbox_relay` reads the checkout's order store. The checkout's order txn also inserts an outbox row. The relay publishes `OrderCreated`, and the worker pays (it inserts nothing).

A checkout with both a `queue_producer` link and a relay on its store is invalid. In async paths, `ok` means "order accepted, payment pending". Payment results never reach the buyer.

**D18. Worker job.** One job per delivered message.

1. `process_time` on the job slot (slots = `replicas × concurrency`; each replica is one consumer).
2. `OrderRequested` only: the order txn on the order store. `idempotent: true` → `INSERT … ON CONFLICT (key) DO NOTHING` (an existing key adds no order). `false` → a plain insert, so redelivery duplicates orders.
3. With a payment link: pay, then confirm, or cancel + restore. The restore goes to the stock store: a kv `INCR` script, or the SQL restore program.
4. Ack.

- **Crash:** with probability `crash_prob` per job (stream `box/{worker}/crash`), the crash happens just before step `k`, where `k` is drawn uniformly from {1, 2, 3, 4} on the same stream. The replica is down for `restart_ms`, and the broker redelivers per D16.
- **Poison:** with probability `poison_prob` per message (stream `box/{worker}/poison`, drawn at the first delivery and stored on the message), every attempt nacks at step 1.
- Counters `requests_total{box=<worker>,outcome=ok|failed|duplicate|poison}`, `crashes_total{box}`.

**D19. Outbox relay.**

- `polling { interval_ms, batch }`: each tick runs one statement on the order store (`SELECT … LIMIT batch FOR UPDATE SKIP LOCKED`; `stmt_time` on a store core, so the DB load grows with the tick rate). It publishes the rows in order, then runs one `UPDATE … SET sent` statement plus a commit.
- `cdc { lag }`: each outbox row is published `lag` after its commit, with no DB statement.
- **Crash:** `crash_prob` per batch (polling) or per row (CDC), stream `box/{relay}/crash`. The crash happens after publishing but before marking sent, so after `restart_ms` the same rows are published again: duplicates. Workers must be idempotent.
- Gauges `outbox_pending{box}` (unsent rows) and, for CDC, `wal_retained_rows{box}` (committed but unacked).

**D20. Reservation expiry.**

- With a `reservation_expiry` box, a purchase stamps `expires_at = commit + scenario.payment_window_ms`. P2a D4's "the checkout gives up at the window" bridge ends.
- A payment timeout, unknown outcome or pending status leaves the order pending.
- Every `interval_ms`, the box runs one txn on the order store. It takes up to `batch` pending orders with `expires_at ≤ now` (`FOR UPDATE SKIP LOCKED`), cancels them and restores their stock (a kv script for kv stock, or the SQL restore). Counter `expired_total{box}`.
- The confirm txn becomes status-guarded. On an expired order, a capture leads to the refund path (D15).
- Without the box, P2a D4 is unchanged.

**D21. Faults, the P2b subset.**

- `Scenario.faults: Vec<Fault>` (default empty, omitted when empty). `Fault { at_ms, target: Role, kind: FaultKind }`. In P2b, `FaultKind` has only `Failover {}`.
- At `at_ms`, the fault hits every box that plays `target` for some link.
- Validation:
  - the role must be played by at least one box;
  - every such box must be a `cache_kv` with `replication: async`. Otherwise the error is `scenario: failover of <id> (<kind>) arrives in P2c`, or `scenario: failover of <id> needs replication async`.
- A fault after the run end never fires.

**D22. Checkout additions.**

- `gc_pause`: `none` | `pauses { prob, duration }`. Each `App` step, with probability `prob` (stream `box/{checkout}/gc`), adds a `duration` sample.
- `stock_check`: `none` | `primary` | `replica` (D11).
- `payment_retry`: a `RetryPolicy`, default `{max_attempts: 1, backoff: none}` (D15).
- `WorkerConfig` has its own `payment_retry`, with the same default.

**D23. New metric IDs.** These are shared with real mode (P6c must emit the same).

| ID | Type | When |
|---|---|---|
| `errors_total{box,code}` with new codes `deadlock`, `throttled`, `cas_timeout`, `fencing` | counter | checkout and worker |
| `batch_size{box=<store>}` | histogram | group commit |
| `pool_wait_ns{box=<pooler>}` | histogram | pooler |
| `server_connections{box}`, `client_connections{box}` | gauges | pooler |
| `replica_lag_ns{box}` | gauge | replication |
| `queue_depth{box=<kv>}` | gauge | cache_kv (commands waiting) |
| `requests_total{box=<kv>,outcome=reserved\|sold_out}` | counters | cache_kv stock |
| `failover_lost_writes_total{box}` | counter | failover |
| `stock_drift{sku}` | gauge | kv stock |
| `queue_depth{box=<queue>}` (ready), `inflight{box}` (delivered, unacked), `consumer_lag{box}` (Kafka: Σ end − committed) | gauges | queue |
| `published_total{box}`, `redeliveries_total{box}`, `dead_letters_total{box}`, `rebalances_total{box}` | counters | queue (and `published_total` per relay) |
| `requests_total{box=<worker>,outcome=ok\|failed\|duplicate\|poison}`, `crashes_total{box}`, `latency_ns{box=<worker>}` | counters, histogram | worker |
| `outbox_pending{box}`, `wal_retained_rows{box}` | gauges | relay |
| `expired_total{box}` | counter | expiry |
| `reconciled_total{box,kind=stock\|confirm\|cancel\|refund}` | counters | reconciler |
| `requests_total{box=<pay>,outcome=error\|rate_limited\|unknown\|pending\|refunded\|replay}`, `webhooks_total{box=<pay>}` | counters | payment |
| `requests_total{box=<buyers>,outcome=pending}` | counter | buyers |

**D24. Event registry.** New `Event` variants append. Each task takes the `trace_key` kind numbers below, in this order, so no two tasks collide:

| Task | Variants (kinds) |
|---|---|
| 8 | `BatchClose { store: u16, sku: u16, r#gen: u32 }` (12) |
| 9 | `RaftDone { txn: u32, seq: u32 }` (13), `TsoDone { txn: u32, seq: u32 }` (14) |
| 12 | `ReplicaApply { store: u16, replica: u16, row: u32, value: i64 }` (15) |
| 13 | `LockExpire { kv: u16, token: u32 }` (16), `KvDone { kv: u16, cmd: u32 }` (17) |
| 14 | `KvReplicate { kv: u16, replica: u16, seq: u32 }` (18), `FaultFire { ix: u16 }` (19) |
| 16 | `PayDone { payment: u32, n: u32 }` (20), `PayRetry { payment: u32, n: u32 }` (21), `Webhook { payment: u32, copy: u32 }` (22), `StatusCheck { payment: u32, n: u32 }` (23), `Settle { payment: u32 }` (24), `Capture { payment: u32 }` (25), `AutoVoid { payment: u32 }` (26) |
| 17 | `Published { queue: u16, msg: u32 }` (27), `Deliver { queue: u16, msg: u32, n: u32 }` (28), `JobStep { job: u32, r#gen: u32 }` (29) |
| 18 | `LeaseExpire { queue: u16, msg: u32, n: u32 }` (30), `WorkerRestart { worker: u16, replica: u16 }` (31) |
| 19 | `RebalanceDone { queue: u16, r#gen: u32 }` (32), `Autoclaim { queue: u16, worker: u16 }` (33) |
| 20 | `RelayTick { relay: u16, r#gen: u32 }` (34), `RelayRestart { relay: u16 }` (35) |
| 21 | `ExpiryTick` (36) |
| 22 | `ReconcileTick { r: u16 }` (37) |

`trace_key` keeps P2a's formula: `splitmix64(splitmix64((kind << 32) | id) ^ second)`. `id` is the first `u32` field (a `u16` is widened); `second` is the second field (the low 32 bits of `value` for `ReplicaApply`), or 0.

**D25. Preset designs** (`testdata/flashsale/presets/`). Every preset keeps preset 04's `buyers`, `lb`, `checkout`, `pay` and `pg` values unless listed.

| Preset | Changes from preset 04 |
|---|---|
| `05-group-commit` | `pg.strategy = {kind:"group_commit", max_batch:32, max_wait_us:500}` |
| `06-row-per-unit` | `pg.strategy = {kind:"row_per_unit", on_empty:"wait_locked"}`; adds box `expiry` = `{kind:"reservation_expiry", interval_ms:1000, batch:100}`, links `expiry→pg order_store`, `expiry→pg stock_store` |
| `07-bucketed` | `pg.strategy = {kind:"bucketed", buckets:8, probes:1}` |
| `08-redis-queue` | boxes, in order: `buyers`, `lb`, `checkout`, `kv`, `pg`, `relay`, `orders`, `worker`, `pay`, `recon`, `expiry` (see below) |

Preset 08's boxes:

| Box | Config |
|---|---|
| `kv` | `{kind:"cache_kv", flavor:"valkey", cmd_time: exponential{20 µs}, script_time: exponential{50 µs}, strategy:{kind:"lua_reservation"}, replication:{kind:"async", replicas:1, lag: exponential{1 ms}}}` |
| `pg` | preset 04's `pg` (its strategy is unused: `pg` is only the order store) |
| `relay` | `{kind:"outbox_relay", mode:{kind:"polling", interval_ms:100, batch:100}, crash_prob:0, restart_ms:5000}` |
| `orders` | `{kind:"queue_stream", publish_time: exponential{2 ms}, deliver_time: exponential{1 ms}, broker:{kind:"kafka", partitions:6, key:"order", rebalance:"consumer", rebalance_ms:3000, commit:"after_process", consumer:"group"}}` |
| `worker` | `{kind:"worker", replicas:3, concurrency:4, pool_size:4, process_time: log_normal{median 5 ms, σ 0.5}, db_timeout_ms:5000, retry:{max_attempts:3, backoff: exponential{50, 500}}, idempotent:true, crash_prob:0, restart_ms:5000, poison_prob:0}` |
| `recon` | `{kind:"reconciler", interval_ms:5000, repair_stock:true, repair_payments:true, settle_after_ms:10000}` |
| `expiry` | `{kind:"reservation_expiry", interval_ms:1000, batch:100}` |

Preset 08's links: `buyers→lb http`, `lb→checkout http`, `checkout→kv stock_store`, `checkout→pg order_store`, `relay→pg outbox_source`, `relay→orders queue_producer`, `worker→orders queue_consumer`, `worker→pg order_store`, `worker→pay payment_provider`, `worker→kv stock_store`, `recon→kv stock_store`, `recon→pg order_store`, `recon→pay payment_provider`, `expiry→pg order_store`, `expiry→kv stock_store`.

**Box defaults:** `testdata/flashsale/box-defaults.json` maps every kind to a default config (minus `id`/`kind`). It is the single source for the UI's `boxDefaults` and for the kind swaps. The P2b defaults:

| Kind | Default config |
|---|---|
| `mysql` | `{isolation:"repeatable_read", max_connections:151, cpu_cores:4, stmt_time: exponential{300 µs}, commit_time: exponential{1 ms}, strategy:{kind:"conditional_update"}, deadlock_detect:true, deadlock_check_ns:1000, lock_wait_timeout_ms:50000}` |
| `distributed_sql` | `{flavor:{kind:"yugabyte", read_committed_enabled:false}, isolation:"repeatable_read", max_connections:300, nodes:3, cores_per_node:2, stmt_time: exponential{500 µs}, commit_time: exponential{1 ms}, raft_rtt: exponential{2 ms}, strategy:{kind:"conditional_update"}}` |
| `nosql` | `{flavor:{kind:"dynamodb", item_wcu:1000}, op_time: exponential{3 ms}, strategy:{kind:"conditional_update"}}` |
| `connection_pooler` | `{flavor:"pgbouncer", mode:"transaction", pool_size:20, max_client_conn:1000, pin_prob:0}` |

The other kinds take preset 04's or preset 08's values.

Every preset, golden and conformance run uses `seed 000000000000002a`, `duration_ms 60000`, `bucket_ms 100` and scenario `alibaba-2012-mini`, unless a case says otherwise.

---

## File Structure

```
schema/src/flashsale/design.rs        # + kinds, strategies, roles, configs, enums (Task 1)
schema/src/flashsale/scenario.rs      # + Scenario.faults, Fault, FaultKind (Task 1)
schema/src/flashsale/output.rs        # + AbortReason, DomainEventKind variants, PaymentEvent, SkuOutcome.cache_value (Task 1)
schema/src/flashsale/mod.rs           # re-exports + tests (Task 1)
schema/generated/flashsale-{params,summary}.schema.json   # regenerated (Task 2)
packages/schema-ts/src/{generated.ts,index.ts}, test/types.test.ts               (Task 2)
sims/flashsale/model/src/
  validate.rs        # kinds, ROLE_TABLE, graph rules, Topology, MODELLED gate (Task 3; gate shrinks per task)
  capabilities.rs    # CAPABILITIES with vendor sources (Task 3)
  values.rs          # per-kind value checks (Task 3)
  sql/mod.rs         # was postgres.rs: pipeline, commit/abort (Task 4)
  sql/programs.rs    # Step + programs per (strategy, txn kind) (Task 4)
  sql/flavor.rs      # read/lock/conflict rules per store kind (Task 4; MySQL 5, DSQL 9, NoSQL 10)
  sql/group_commit.rs  (Task 8)
  stock.rs           # StockTable: per-SKU layouts, rows, claims (Task 4)
  locks.rs           # + lock modes, gap locks, deadlock rules, skip-locked scan (Tasks 4, 5, 6)
  nosql.rs           # DynamoDB token buckets, Cassandra LWT queue (Task 10)
  pooler.rs          # client gate, server pool, pinning (Task 11)
  replica.rs         # replica copies, applies, stock_check (Task 12)
  kv.rs              # cache_kv server, scripts, replication, failover (Tasks 13, 14)
  faults.rs          # Scenario.faults scheduling (Task 14)
  fakepay.rs         # Provider state machine + GoPcg (Task 15)
  payment.rs         # payment calls, retries, webhooks, pending, capture, refunds (Task 16; moves P2a payment code out of model.rs)
  queue/mod.rs       # messages, deliveries, leases, DLQ; rabbitmq/nats/sqs (Tasks 17, 18)
  queue/kafka.rs     # partitions, offsets, rebalance, share groups (Task 19)
  queue/streams.rs   # redis streams PEL + XAUTOCLAIM (Task 19)
  worker.rs          # jobs (Task 17); crash, poison, idempotency (Task 18)
  outbox.rs          # polling / CDC relay (Task 20)
  expiry.rs          # reservation expiry job (Task 21)
  reconciler.rs      # stock + payment repair (Task 22)
  model.rs, entities.rs, truth.rs, checks.rs, metrics.rs, lib.rs, real.rs  # modified across tasks
  tests/common/mod.rs            # + design/box builders (Task 4 onward)
  tests/{mysql,row_per_unit,bucketed,group_commit,distributed_sql,nosql,pooler,replicas,locks,kv,fakepay,payment_flows,queue,kafka,worker,outbox,expiry,reconciler,presets_p2b}.rs
testdata/flashsale/presets/05-group-commit.json 06-row-per-unit.json 07-bucketed.json 08-redis-queue.json
testdata/flashsale/box-defaults.json
testdata/flashsale/scenarios/redis-failover.json  reservation-ttl-demo.json
testdata/goldens/flashsale-stores-async.json
testdata/conformance/flashsale-stores-async.json
sims/flashsale/ui/src/{catalogue,hints,capabilities,roles,validate,presets,metrics,results}.ts + tests (Task 24)
apps/web/components/workspace/inspector/{inspector.tsx,connections.tsx}, apps/web/lib/content/presets.ts, tests, e2e (Task 25)
sims/flashsale/content/boxes/*.mdx (Task 26)
CONTRIBUTING.md, sims/flashsale/model/tests/perf.rs (Task 27)
```

`model.rs` keeps the buyer flow, the LB and the checkout. Payment code moves to `payment.rs` in Task 16. If `model.rs` passes about 1,200 lines, split the checkout flow into `checkout.rs` along its `impl FlashSale` block (P2a's split rule).

---
### Task 1: Schema types for every P2b box, strategy, role, fault and payment knob

**Files:**
- Modify: `schema/src/flashsale/design.rs`, `schema/src/flashsale/scenario.rs`, `schema/src/flashsale/output.rs`, `schema/src/flashsale/mod.rs` (re-exports + tests)
- Modify (struct-literal fallout only): any Rust file that `cargo build --locked --workspace --all-targets` reports. Add the new field's default value; change no behaviour.

**Interfaces:**
- Consumes: the landed types (table above).
- Produces:
  - **Derives:** every new type derives `Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq`. Field-less enums also derive `Copy, Eq`. Inputs carry `deny_unknown_fields`, enums use `rename_all = "snake_case"`, and tagged unions use `tag = "kind"` with `{}` field-less variants.
  - **Defaults:** each defaulted field is `#[serde(default…, skip_serializing_if = "is_default")]`, with `fn is_default<T: Default + PartialEq>(t: &T) -> bool` in `design.rs`.

  **`design.rs`, `BoxConfig` gains, in this order:**
  - `Mysql(MysqlConfig)`
  - `DistributedSql(DistributedSqlConfig)`
  - `Nosql(NosqlConfig)`
  - `ConnectionPooler(ConnectionPoolerConfig)`
  - `CacheKv(CacheKvConfig)`
  - `QueueStream(QueueStreamConfig)`
  - `Worker(WorkerConfig)`
  - `OutboxRelay(OutboxRelayConfig)`
  - `Reconciler(ReconcilerConfig)`
  - `ReservationExpiry(ReservationExpiryConfig)`

  **`Role` gains:** `OrderStore`, `QueueProducer`, `QueueConsumer`, `LockBackend`, `OutboxSource`, `Upstream`.

  **`StockStrategy` gains:**
  - `GroupCommit { max_batch: u32, max_wait_us: u32 }`
  - `RowPerUnit { on_empty: OnEmpty }`
  - `Bucketed { buckets: u32, probes: u32 }`
  - `LuaReservation {}`
  - `KvDecr {}`
  - `RedisLock { ttl_ms: u32, fencing: bool }`
  - `AdvisoryLock { scope: LockScope }`

  **New enums and helpers:**
  - `OnEmpty { SoldOut, WaitLocked }`
  - `LockScope { Session, Transaction }`
  - `PerUserLimitCheck` gains `LockingRead`
  - `Replication { None {}, Async { replicas: u32, lag: Dist } }`, with `Default` = `None {}`

  **Existing configs gain:**
  - `PostgresConfig`: `#[serde(default, skip_serializing_if = "is_default")] pub replication: Replication`
  - `CheckoutConfig`:
    - `gc_pause: GcPause` (default `None {}`)
    - `stock_check: StockCheck` (default `None`)
    - `#[serde(default = "no_retry", skip_serializing_if = "is_no_retry")] payment_retry: RetryPolicy`, where `pub fn no_retry() -> RetryPolicy { RetryPolicy { max_attempts: 1, backoff: Backoff::None {} } }`
  - `GcPause { None {}, Pauses { prob: f64, duration: Dist } }`
  - `StockCheck { None, Primary, Replica }`
  - `PaymentConfig`, all defaulted:
    - `error_prob: f64`, `unknown_outcome_prob: f64`, `rate_limit_per_s: u32`
    - `capture: Capture` = `Immediate {}` | `Delayed { after_ms: u32, auto_void_ms: u32 }`
    - `pending: PendingMode` = `Off {}` | `On { prob: f64, settle: Dist, settle_fail_prob: f64, status_check: StatusCheck }`
    - `webhooks: Webhooks` = `Off {}` | `On { delay: Dist, duplicate_prob: f64, late_auth_prob: f64, late_auth_delay: Dist }`
  - `StatusCheck { first_after_ms: u32, interval_ms: u32, max_checks: u32 }`

  **New configs:**
  - `MysqlConfig { isolation: Isolation, max_connections: u32, cpu_cores: u32, stmt_time: Dist, commit_time: Dist, strategy: StockStrategy, deadlock_detect: bool, deadlock_check_ns: u32, lock_wait_timeout_ms: u32, replication: Replication (defaulted) }`
  - `DistributedSqlConfig { flavor: DsqlFlavor, isolation: Isolation, max_connections: u32, nodes: u32, cores_per_node: u32, stmt_time: Dist, commit_time: Dist, raft_rtt: Dist, strategy: StockStrategy }`
  - `DsqlFlavor { Yugabyte { read_committed_enabled: bool }, Tidb { tso_time: Dist } }`
  - `NosqlConfig { flavor: NosqlFlavor, op_time: Dist, strategy: StockStrategy }`
  - `NosqlFlavor { Dynamodb { item_wcu: u32 }, CassandraLwt { rounds: u32, rtt: Dist, cas_timeout_ms: u32 } }`
  - `ConnectionPoolerConfig { flavor: PoolerFlavor, mode: PoolMode, pool_size: u32, max_client_conn: u32, pin_prob: f64 }`
  - `PoolerFlavor { Pgbouncer, Proxysql, RdsProxy }`
  - `PoolMode { Session, Transaction }`
  - `CacheKvConfig { flavor: KvFlavor, cmd_time: Dist, script_time: Dist, strategy: StockStrategy, replication: Replication (defaulted) }`
  - `KvFlavor { Valkey, Redis, Memcached }`
  - `QueueStreamConfig { broker: Broker, publish_time: Dist, deliver_time: Dist }`
  - `Broker`:
    - `Kafka { partitions: u32, key: PartitionKey, rebalance: Rebalance, rebalance_ms: u32, commit: OffsetCommit, consumer: KafkaConsumer }`
    - `Rabbitmq { prefetch: u32, delivery_limit: u32, dead_letter: bool, memory_alarm_msgs: u32 }`
    - `Nats { ack_wait_ms: u32, max_deliver: u32, max_ack_pending: u32 }`
    - `RedisStreams { autoclaim_idle_ms: u32, autoclaim_interval_ms: u32 }`
    - `Sqs { visibility_timeout_ms: u32, max_receive_count: u32, dead_letter: bool }`
  - Kafka enums: `PartitionKey { Sku, Order }`, `Rebalance { Classic, Consumer }`, `OffsetCommit { AfterProcess, BeforeProcess }`, `KafkaConsumer { Group, Share }`
  - `WorkerConfig { replicas: u32, concurrency: u32, pool_size: u32, process_time: Dist, db_timeout_ms: u32, retry: RetryPolicy, idempotent: bool, crash_prob: f64, restart_ms: u32, poison_prob: f64, payment_retry: RetryPolicy (defaulted like the checkout's) }`
  - `OutboxRelayConfig { mode: OutboxMode, crash_prob: f64, restart_ms: u32 }`
  - `OutboxMode { Polling { interval_ms: u32, batch: u32 }, Cdc { lag: Dist } }`
  - `ReconcilerConfig { interval_ms: u32, repair_stock: bool, repair_payments: bool, settle_after_ms: u32 }`
  - `ReservationExpiryConfig { interval_ms: u32, batch: u32 }`

  **`scenario.rs`:**
  - `Scenario` gains `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub faults: Vec<Fault>`
  - `Fault { at_ms: u32, target: Role, kind: FaultKind }`
  - `FaultKind { Failover {} }`

  **`output.rs`:**
  - `AbortReason` gains `Deadlock`, `Throttled`, `CasTimeout`, `Fencing`.
  - `DomainEventKind` gains:
    - `Reserved { sku: SkuId, value: i64 }`
    - `Published { message: u32 }`, `Delivered { message: u32 }`, `Acked { message: u32 }`, `DeadLettered { message: u32 }`
    - `WorkerCrashed`
    - `PaymentPending`, `PaymentRefunded`
    - `Webhook { status: PaymentEvent }`
    - `Expired { order: u32 }`
    - `Reconciled { sku: SkuId, value: i64 }`
    - `Failover { lost: u32 }`
    - `LockExpired { sku: SkuId }`
  - `PaymentEvent { Captured, Declined, Refunded }`
  - `SkuOutcome` gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub cache_value: Option<i64>`

  **`mod.rs`:** re-exports every new public name at the crate root.

- [ ] **Step 1: Write the failing tests** in `schema/src/flashsale/mod.rs`, beside P2a's tests:

```rust
const P2B_SHAPE: &str = r#"{"design":{"boxes":[
  {"id":"buyers","kind":"buyers"},
  {"id":"checkout","kind":"checkout","replicas":1,"threads_per_replica":4,"pool_size":4,
   "app_time":{"kind":"constant","ns":2000000},"idempotency":true,"per_user_limit_check":"locking_read",
   "db_timeout_ms":5000,"retry":{"max_attempts":3,"backoff":{"kind":"none"}},
   "gc_pause":{"kind":"pauses","prob":0.01,"duration":{"kind":"constant","ns":300000000}},
   "stock_check":"replica","payment_retry":{"max_attempts":2,"backoff":{"kind":"fixed","ms":100}}},
  {"id":"my","kind":"mysql","isolation":"repeatable_read","max_connections":151,"cpu_cores":4,
   "stmt_time":{"kind":"constant","ns":300000},"commit_time":{"kind":"constant","ns":1000000},
   "strategy":{"kind":"redis_lock","ttl_ms":100,"fencing":true},"deadlock_detect":true,
   "deadlock_check_ns":1000,"lock_wait_timeout_ms":50000,
   "replication":{"kind":"async","replicas":2,"lag":{"kind":"exponential","mean_ns":5000000}}},
  {"id":"ti","kind":"distributed_sql","flavor":{"kind":"tidb","tso_time":{"kind":"constant","ns":500000}},
   "isolation":"read_committed","max_connections":300,"nodes":3,"cores_per_node":2,
   "stmt_time":{"kind":"constant","ns":500000},"commit_time":{"kind":"constant","ns":1000000},
   "raft_rtt":{"kind":"constant","ns":2000000},"strategy":{"kind":"bucketed","buckets":8,"probes":2}},
  {"id":"cas","kind":"nosql","flavor":{"kind":"cassandra_lwt","rounds":4,"rtt":{"kind":"constant","ns":1000000},
   "cas_timeout_ms":1000},"op_time":{"kind":"constant","ns":3000000},"strategy":{"kind":"conditional_update"}},
  {"id":"bouncer","kind":"connection_pooler","flavor":"proxysql","mode":"transaction","pool_size":20,
   "max_client_conn":1000,"pin_prob":0.1},
  {"id":"mc","kind":"cache_kv","flavor":"memcached","cmd_time":{"kind":"constant","ns":20000},
   "script_time":{"kind":"constant","ns":50000},"strategy":{"kind":"kv_decr"}},
  {"id":"rabbit","kind":"queue_stream","broker":{"kind":"rabbitmq","prefetch":10,"delivery_limit":20,
   "dead_letter":true,"memory_alarm_msgs":100000},"publish_time":{"kind":"constant","ns":1000000},
   "deliver_time":{"kind":"constant","ns":1000000}},
  {"id":"worker","kind":"worker","replicas":2,"concurrency":4,"pool_size":4,
   "process_time":{"kind":"constant","ns":5000000},"db_timeout_ms":5000,
   "retry":{"max_attempts":3,"backoff":{"kind":"none"}},"idempotent":false,"crash_prob":0.01,
   "restart_ms":5000,"poison_prob":0.001},
  {"id":"relay","kind":"outbox_relay","mode":{"kind":"cdc","lag":{"kind":"constant","ns":50000000}},
   "crash_prob":0,"restart_ms":5000},
  {"id":"recon","kind":"reconciler","interval_ms":5000,"repair_stock":true,"repair_payments":false,
   "settle_after_ms":10000},
  {"id":"expiry","kind":"reservation_expiry","interval_ms":1000,"batch":100},
  {"id":"pay","kind":"payment","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,"timeout_ms":2000,
   "error_prob":0.01,"unknown_outcome_prob":0.01,"rate_limit_per_s":100,
   "capture":{"kind":"delayed","after_ms":1000,"auto_void_ms":259200000},
   "pending":{"kind":"on","prob":0.1,"settle":{"kind":"constant","ns":60000000000},"settle_fail_prob":0.1,
              "status_check":{"first_after_ms":60000,"interval_ms":30000,"max_checks":3}},
   "webhooks":{"kind":"on","delay":{"kind":"constant","ns":1000000000},"duplicate_prob":0.1,
               "late_auth_prob":0.005,"late_auth_delay":{"kind":"constant","ns":600000000000}}}],
 "links":[{"from":"checkout","to":"my","role":"stock_store"},{"from":"worker","to":"my","role":"order_store"},
  {"from":"checkout","to":"rabbit","role":"queue_producer"},{"from":"worker","to":"rabbit","role":"queue_consumer"},
  {"from":"checkout","to":"mc","role":"lock_backend"},{"from":"relay","to":"my","role":"outbox_source"},
  {"from":"bouncer","to":"my","role":"upstream"}]},
 "scenario":{"skus":[{"id":"sku-0","stock":500}],
  "buyers":{"count":10,"arrival":{"kind":"uniform","window_ms":1000},"double_click_prob":0,
   "double_click_delay":{"kind":"constant","ns":0},"think_time":{"kind":"constant","ns":0},
   "retry":{"max_attempts":1,"backoff":{"kind":"none"}},"timeout_ms":10000},
  "payment_window_ms":900000,
  "faults":[{"at_ms":5000,"target":"stock_store","kind":{"kind":"failover"}}]}}"#;

#[test] fn p2b_params_round_trip_exactly() {
    let p: FlashSaleParams = serde_json::from_str(P2B_SHAPE).unwrap();
    assert!(matches!(p.design.boxes[2].config, BoxConfig::Mysql(MysqlConfig {
        strategy: StockStrategy::RedisLock { ttl_ms: 100, fencing: true }, .. })));
    assert_eq!(p.scenario.faults, vec![Fault { at_ms: 5000, target: Role::StockStore, kind: FaultKind::Failover {} }]);
    let v: serde_json::Value = serde_json::from_str(P2B_SHAPE).unwrap();
    assert_eq!(serde_json::to_value(&p).unwrap(), v);
}
#[test] fn p2a_defaults_are_omitted() {
    let p: FlashSaleParams = serde_json::from_str(PRESET_SHAPE).unwrap();
    let v = serde_json::to_value(&p).unwrap();
    for (ptr, key) in [("/design/boxes/2", "gc_pause"), ("/design/boxes/2", "stock_check"),
        ("/design/boxes/2", "payment_retry"), ("/design/boxes/3", "replication"),
        ("/design/boxes/4", "error_prob"), ("/design/boxes/4", "capture"), ("/design/boxes/4", "pending"),
        ("/design/boxes/4", "webhooks"), ("/scenario", "faults")] {
        assert!(v.pointer(ptr).unwrap().get(key).is_none(), "{ptr} has {key}");
    }
}
#[test] fn unknown_fields_rejected_in_p2b_types() {
    let base: serde_json::Value = serde_json::from_str(P2B_SHAPE).unwrap();
    for ptr in ["/design/boxes/2", "/design/boxes/2/replication", "/design/boxes/3/flavor",
        "/design/boxes/4/flavor", "/design/boxes/5", "/design/boxes/6", "/design/boxes/7/broker",
        "/design/boxes/8", "/design/boxes/9/mode", "/design/boxes/10", "/design/boxes/11",
        "/design/boxes/12/pending", "/design/boxes/12/pending/status_check", "/design/boxes/12/webhooks",
        "/design/boxes/1/gc_pause", "/scenario/faults/0", "/scenario/faults/0/kind", "/design/boxes/2/strategy"] {
        let mut v = base.clone();
        v.pointer_mut(ptr).unwrap().as_object_mut().unwrap().insert("bogus".into(), 1.into());
        let e = serde_json::from_value::<FlashSaleParams>(v).unwrap_err().to_string();
        assert!(e.contains("bogus"), "{ptr}: {e}");
    }
}
#[test] fn p2b_output_shapes() {
    let sku = || Ident::try_from("sku-0").unwrap();
    let ev = |kind| serde_json::to_value(DomainEvent { id: 1, t_ns: 2, box_id: Ident::try_from("kv").unwrap(),
        buyer: 3, attempt: 4, kind }).unwrap()["kind"].clone();
    assert_eq!(ev(DomainEventKind::Reserved { sku: sku(), value: 9 }), serde_json::json!({"type":"reserved","sku":"sku-0","value":9}));
    assert_eq!(ev(DomainEventKind::Failover { lost: 3 }), serde_json::json!({"type":"failover","lost":3}));
    assert_eq!(ev(DomainEventKind::Webhook { status: PaymentEvent::Captured }), serde_json::json!({"type":"webhook","status":"captured"}));
    assert_eq!(serde_json::to_value(AbortReason::CasTimeout).unwrap(), "cas_timeout");
    let o = SkuOutcome { id: sku(), initial: 1, confirmed: 1, true_remaining: 0, row_value: 0, cache_value: None };
    assert!(serde_json::to_value(&o).unwrap().get("cache_value").is_none());
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-schema flashsale`. Expected: FAIL to compile (`MysqlConfig`, `Fault` and the others are undefined).
- [ ] **Step 3: Implement the types** listed in Interfaces. The P2a types keep their field order, and new fields go last.
  - If schemars renders a `#[serde(default)]` field as required, add `#[schemars(default)]`, so TypeScript marks it optional.
  - Then fix every struct literal that `cargo build --locked --workspace --all-targets` reports (`..Default::default()` is not available, so write the default value).
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-schema && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS. P2a's `params_round_trip_exactly` passes unchanged, and the goldens match (D1: no request changed).
- [ ] **Step 5:** `cargo fmt -p failcraft-schema`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: JSON Schema export and TypeScript types

**Files:**
- Modify (generated): `schema/generated/flashsale-params.schema.json`, `schema/generated/flashsale-summary.schema.json`, `packages/schema-ts/src/generated.ts`
- Modify: `packages/schema-ts/src/index.ts`, `packages/schema-ts/test/types.test.ts`

**Interfaces:**
- Consumes: Task 1's types.
- Produces: `@failcraft/schema-ts` exports every new type name that `generated.ts` emits (the P2a-23 rule). For example: `MysqlConfig`, `CacheKvConfig`, `QueueStreamConfig`, `Broker`, `WorkerConfig`, `OutboxRelayConfig`, `ReconcilerConfig`, `ReservationExpiryConfig`, `ConnectionPoolerConfig`, `DistributedSqlConfig`, `NosqlConfig`, `Replication`, `Fault`, `FaultKind`, `PaymentEvent`, `GcPause`, `StockCheck`, `Capture`, `PendingMode`, `Webhooks`, `StatusCheck`. Report any name the generator does not emit, and drop it.

- [ ] **Step 1: Write the failing type test** in `packages/schema-ts/test/types.test.ts`:

```ts
test("p2b box kinds and roles are in the union", () => {
  const kinds: BoxSpec["kind"][] = ["mysql", "distributed_sql", "nosql", "connection_pooler", "cache_kv",
    "queue_stream", "worker", "outbox_relay", "reconciler", "reservation_expiry"];
  const roles: Role[] = ["order_store", "queue_producer", "queue_consumer", "lock_backend", "outbox_source", "upstream"];
  const f: Fault = { at_ms: 1, target: "stock_store", kind: { kind: "failover" } };
  expect([kinds.length, roles.length, f.at_ms]).toEqual([10, 6, 1]);
});
```

- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: FAIL (`"mysql"` is not assignable to the `kind` union).
- [ ] **Step 3: Regenerate and export.** Run `PATH=/opt/homebrew/bin:$PATH make schema`, then add the new names to `index.ts`.
- [ ] **Step 4: Verify.** Run `PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: all exit 0. `gen --check` reports no drift and no `conflicting $defs` error.
- [ ] **Step 5:** Biome-format the touched TS files. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Validation: kinds, role table, capability matrix, graph rules, topology, preset files

**Files:**
- Modify: `sims/flashsale/model/src/validate.rs`, `sims/flashsale/model/src/lib.rs` (new `pub use`, and the `MODELLED` gate in `parse_and_validate`)
- Create: `sims/flashsale/model/src/capabilities.rs` (moves `Capability`/`CAPABILITIES` out of `validate.rs`), `sims/flashsale/model/src/values.rs` (per-kind value checks; P2a's `positive`/`prob`/`dist`/`retry` move here)
- Modify (mechanical, no behaviour change): `src/model.rs`, `src/postgres.rs`, `src/metrics.rs`, `src/real.rs`, wherever they read `topo.stores[i].0` / `.1`
- Create: `testdata/flashsale/presets/{05-group-commit,06-row-per-unit,07-bucketed,08-redis-queue}.json`, `testdata/flashsale/box-defaults.json` (D25; biome-formatted)
- Test: `sims/flashsale/model/tests/validate.rs`. The case "design: at most one postgres box in P2a" becomes a two-checkout case expecting the D2 message. Add the new tests below.

**Interfaces:**
- Consumes: Task 1's types.
- Produces (`pub` from the crate root):
  - **Stores:**
    - `pub struct StoreTopo { pub box_ix: usize, pub cfg: StoreCfg }`
    - `pub enum StoreCfg { Postgres(PostgresConfig), Mysql(MysqlConfig), DistributedSql(DistributedSqlConfig), Nosql(NosqlConfig), CacheKv(CacheKvConfig) }`
    - `StoreCfg` methods: `strategy(&self) -> &StockStrategy`, `isolation(&self) -> Isolation` (the effective one: Yugabyte RC without the flag → `RepeatableRead`; nosql and kv → `ReadCommitted`), `kind_name(&self) -> &'static str`, `is_sql(&self) -> bool` (postgres, mysql, distributed_sql), `max_connections(&self) -> Option<u32>`, `replication(&self) -> &Replication`
  - **`Topology` changes:**
    - `stores: Vec<StoreTopo>` (was `Vec<(usize, PostgresConfig)>`). It lists only the linked stores, in box order.
    - Gains `stock_store: usize` and `order_store: usize` (indices into `stores`; equal unless the stock store is a kv).
    - Gains `poolers: Vec<PoolerTopo>`, `queues: Vec<QueueTopo>`, `workers: Vec<WorkerTopo>`, `relays: Vec<RelayTopo>`, `reconcilers: Vec<ReconcilerTopo>`, `expiry: Option<ExpiryTopo>`, `faults: Vec<FaultTopo>`.
  - `CheckoutTopo` gains:
    - `db: Option<usize>`: the SQL/NoSQL store its pool connects to (the order store, or the stock store when it is not a kv; `None` for kv stock with only a queue)
    - `pooler: Option<usize>`, `queue: Option<usize>`, `lock_backend: Option<usize>`
    - `store` stays the resolved stock store.
  - **The other topology structs:**
    - `PoolerTopo { box_ix, cfg: ConnectionPoolerConfig, upstream: usize }`
    - `QueueTopo { box_ix, cfg: QueueStreamConfig }`
    - `WorkerTopo { box_ix, cfg: WorkerConfig, queue: usize, db: usize, pooler: Option<usize>, stock_store: Option<usize>, payment: Option<usize> }`
    - `RelayTopo { box_ix, cfg: OutboxRelayConfig, source: usize, queue: usize, pooler: Option<usize> }`
    - `ReconcilerTopo { box_ix, cfg: ReconcilerConfig, stock_store: Option<usize>, order_store: Option<usize>, payment: Option<usize> }`
    - `ExpiryTopo { box_ix, cfg: ReservationExpiryConfig, order_store: usize, stock_store: usize }`
    - `FaultTopo { at_ns: u64, stores: Vec<usize>, kind: FaultKind }`
  - **Capabilities:** `Capability { kind, flavor: Option<&'static str>, pub strategies, pub isolations, pub source: &'static str }` with `kind_name()` and a new `flavor_name() -> Option<&'static str>`. `pub fn capability(cfg: &StoreCfg) -> &'static Capability` returns the flavor row when one exists, else the kind row.
  - **Gate:** `const MODELLED: &[&str]` in `validate.rs` starts as `["buyers","load_balancer","checkout","postgres","payment"]`. `parse_and_validate` returns `"{id}: {kind} is not modelled yet"` for the first box (in design order) whose kind is not listed. Each later task adds its kinds; Task 22 deletes the gate. `validate()` itself never checks the gate.

**Role table** (`ROLE_TABLE`, appended; `SQL` = postgres | mysql | distributed_sql; `DB` = SQL | connection_pooler):

| From | Role | To |
|---|---|---|
| checkout | stock_store | SQL, nosql, cache_kv, connection_pooler |
| checkout | order_store | DB |
| checkout | queue_producer | queue_stream |
| checkout | lock_backend | cache_kv |
| connection_pooler | upstream | SQL |
| worker | queue_consumer | queue_stream |
| worker | order_store | DB |
| worker | stock_store | SQL, nosql, cache_kv, connection_pooler |
| worker | payment_provider | payment |
| outbox_relay | outbox_source | DB |
| outbox_relay | queue_producer | queue_stream |
| reconciler | stock_store | cache_kv |
| reconciler | order_store | DB |
| reconciler | payment_provider | payment |
| reservation_expiry | order_store | DB |
| reservation_expiry | stock_store | SQL, nosql, cache_kv, connection_pooler |

**Capability matrix** (`capabilities.rs`). Each row cites the vendor page that justifies it in `source`.

| Kind (flavor) | Strategies | Isolations |
|---|---|---|
| postgres | naive_rmw, select_for_update, optimistic, conditional_update, group_commit, row_per_unit, bucketed, redis_lock, advisory_lock | RC, RR, SER |
| mysql | same minus advisory_lock | RC, RR, SER |
| distributed_sql (yugabyte) | the mysql list | RC, RR, SER |
| distributed_sql (tidb) | the mysql list minus row_per_unit | RC, RR |
| nosql (dynamodb, cassandra_lwt) | naive_rmw, optimistic, conditional_update, bucketed | — |
| cache_kv (valkey, redis) | lua_reservation, kv_decr | — |
| cache_kv (memcached) | kv_decr | — |

**Graph rules,** after P2a's, in this order. Every message is verbatim.

1. `"{id}: needs exactly one upstream link"` (pooler).
   `"{id}: {flavor} cannot front {up} ({kind})"` (D10 table).
2. `"design: every stock_store link must reach the same store (found {a} and {b})"`.
   `"design: every order_store link must reach the same store (found {a} and {b})"`.
3. `"{id}: order_store must reach the stock store {s}"`: with a non-kv stock store, every order_store link must resolve to it.
   `"{id}: a cache_kv stock store needs an order_store or queue_producer link"`.
4. `"{id}: at most one queue_producer link"` (checkout).
   `"{id}: publishes directly and through outbox relay {r}; pick one"`.
5. `"{id}: needs a queue_producer and a queue_consumer"` (queue).
   `"{id}: needs exactly one queue_consumer link"`, `"{id}: needs exactly one order_store link"` (worker).
   `"{id}: a payment_provider link needs a stock_store link to restore stock"` (worker).
6. `"{id}: needs exactly one outbox_source and one queue_producer link"` (relay).
   `"{id}: outbox_source must reach the order store {s}"`.
7. `"{id}: strategy redis_lock needs a lock_backend link"`.
   `"{id}: lock_backend link needs strategy redis_lock on {s}"`.
8. `"{id}: stock_check replica needs replication on {s}"`.
9. `"{id}: repair_stock needs a cache_kv stock_store link and an order_store link"`.
   `"{id}: repair_payments needs order_store and payment_provider links"`.
10. `"{id}: needs order_store and stock_store links"` (expiry).
    `"design: at most one reservation_expiry box"`.
11. Capabilities:
    `"{id}: strategy {tag} not supported by {kind}"`, or `… by {flavor}` when a flavor row refuses it (e.g. `kv: strategy lua_reservation not supported by memcached`).
    `"{id}: isolation {iso} not supported by {kind|flavor}"`.
12. Values (`values.rs`, using P2a's helpers and message shapes):
    - positive: every `*_ms` timer, `replicas`, `concurrency`, `pool_size`, `max_connections`, `cpu_cores`, `nodes`, `cores_per_node`, `max_client_conn`, `partitions`, `prefetch`, `delivery_limit`, `max_deliver`, `max_ack_pending`, `max_receive_count`, `max_batch`, `buckets`, `probes`, `rounds`, `item_wcu`, `batch`, `ttl_ms`, `interval_ms`
    - probabilities in [0, 1]: every `*_prob`
    - dists: every `Dist`
    - caps:
      - `"{id}: strategy.buckets must be ≤ 1024"`, `"{id}: strategy.probes must be ≤ strategy.buckets"`
      - `"{id}: strategy.max_batch must be ≤ 4096"`, `"{id}: broker.partitions must be ≤ 1024"`
      - `"{id}: replication.replicas must be ≤ 8"`, `"{id}: replicas × concurrency must be ≤ 100000"`
      - `"{id}: pgbouncer requires pin_prob 0"`
      - `"scenario: sku {sku} stock must be ≤ 1000000 for row_per_unit"`
13. Faults (D21):
    `"scenario: fault target {role} is played by no box"`.
    `"scenario: failover of {id} ({kind}) arrives in P2c"`.
    `"scenario: failover of {id} needs replication async"`.

Rules 1–11 produce the same first error for a given design every time (fixed order, boxes in design order).

- [ ] **Step 1: Write the failing tests** in `tests/validate.rs`. `p2b_params(design)` pairs a design with `base_scenario()`. `Mutation` is P2a's alias.

```rust
fn p2b_params(design: Value) -> FlashSaleParams {
    serde_json::from_value(json!({"design": design, "scenario": base_scenario()})).unwrap()
}
#[test] fn p2b_presets_validate() {
    for p in ["05-group-commit", "06-row-per-unit", "07-bucketed", "08-redis-queue"] {
        validate(&p2b_params(preset(p))).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}
#[test] fn topology_resolves_preset_08() {
    let t = validate(&p2b_params(preset("08-redis-queue"))).unwrap();
    let id = |s: usize| t.box_ids[t.stores[s].box_ix].as_str();
    assert_eq!((id(t.stock_store), id(t.order_store)), ("kv", "pg"));
    assert_eq!(t.checkouts[0].db.map(id), Some("pg"));
    assert_eq!((t.workers.len(), t.relays.len(), t.reconcilers.len()), (1, 1, 1));
    assert_eq!(id(t.relays[0].source), "pg");
    assert!(t.expiry.is_some() && t.faults.is_empty());
}
#[test] fn box_defaults_cover_every_kind_and_swaps_validate() {
    let d = testdata("flashsale/box-defaults.json");
    let kinds: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(kinds.len(), 15);
    for kind in ["mysql", "distributed_sql", "nosql"] {
        let mut design = preset("04-conditional-update");
        let mut b = d[kind].clone();
        b["id"] = json!("pg"); b["kind"] = json!(kind);
        set(&mut design, "/boxes/3", b);
        validate(&p2b_params(design)).unwrap_or_else(|e| panic!("{kind}: {e}"));
    }
}
#[test] fn rejects_invalid_p2b_designs() {
    let cases: Vec<(&str, Mutation, &str)> = vec![
        ("worker without queue", Box::new(|d, _| drop_link(d, "worker", "orders")), "worker: needs exactly one queue_consumer link"),
        ("two stock stores", Box::new(|d, _| { add_box(d, json!({"id":"kv2","kind":"cache_kv","flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":1},"script_time":{"kind":"constant","ns":1},"strategy":{"kind":"lua_reservation"}}));
            relink(d, "worker", "kv", "kv2") }), "design: every stock_store link must reach the same store (found kv and kv2)"),
        ("pgbouncer fronting mysql", Box::new(|d, _| { swap_to_mysql(d, "pg"); insert_pooler(d, "pgbouncer") }), "bouncer: pgbouncer cannot front pg (mysql)"),
        ("probes > buckets", Box::new(|d, _| set(d, "/boxes/4/strategy", json!({"kind":"bucketed","buckets":4,"probes":5}))), "pg: strategy.probes must be ≤ strategy.buckets"),
        ("zero partitions", Box::new(|d, _| set(d, "/boxes/6/broker/partitions", json!(0))), "orders: broker.partitions must be > 0"),
        ("direct + outbox", Box::new(|d, _| add_link(d, "checkout", "orders", "queue_producer")), "checkout: publishes directly and through outbox relay relay; pick one"),
        ("failover on postgres", Box::new(|_, s| s["faults"] = json!([{"at_ms":1000,"target":"order_store","kind":{"kind":"failover"}}])), "scenario: failover of pg (postgres) arrives in P2c"),
        ("failover without replication", Box::new(|d, s| { set(d, "/boxes/3/replication", json!({"kind":"none"}));
            s["faults"] = json!([{"at_ms":1000,"target":"stock_store","kind":{"kind":"failover"}}]) }), "scenario: failover of kv needs replication async"),
        ("memcached lua", Box::new(|d, _| set(d, "/boxes/3/flavor", json!("memcached"))), "kv: strategy lua_reservation not supported by memcached"),
        ("redis_lock without backend", Box::new(|d, _| set_store_strategy_pg(d, json!({"kind":"redis_lock","ttl_ms":100,"fencing":false}))), "checkout: strategy redis_lock needs a lock_backend link"),
        ("tidb serializable", Box::new(|d, _| swap_to_tidb_serializable(d)), "pg: isolation serializable not supported by tidb"),
        ("two expiry boxes", Box::new(|d, _| dup_box(d, "expiry", "expiry2")), "design: at most one reservation_expiry box"),
    ];
    for (name, mutate, want) in cases {
        let (mut d, mut s) = (preset("08-redis-queue"), base_scenario());
        mutate(&mut d, &mut s);
        let p: FlashSaleParams = serde_json::from_value(json!({"design": d, "scenario": s})).unwrap();
        let e = validate(&p).err().unwrap_or_else(|| panic!("{name}: accepted"));
        assert!(e.contains(want), "{name}: {e}");
    }
}
#[test] fn capability_rows_match_the_matrix() {
    let row = |k: &str, f: Option<&str>| CAPABILITIES.iter().find(|c| c.kind_name() == k && c.flavor_name() == f).unwrap();
    assert!(row("postgres", None).strategies.contains(&"advisory_lock"));
    assert!(!row("mysql", None).strategies.contains(&"advisory_lock"));
    assert_eq!(row("cache_kv", Some("memcached")).strategies, &["kv_decr"]);
    assert!(!row("distributed_sql", Some("tidb")).isolations.contains(&Isolation::Serializable));
    assert!(CAPABILITIES.iter().all(|c| c.source.starts_with("https://")));
}
#[test] fn unmodelled_kinds_are_gated_by_name() {
    let e = try_build(&request(preset("08-redis-queue"), base_scenario(), "000000000000002a", 1000)).err().unwrap();
    assert!(e.ends_with("is not modelled yet"), "{e}");
}
```

Define the small mutation helpers next to the test:
- `drop_link(d, from, to)`, `add_link(d, from, to, role)`, `relink(d, from, old_to, new_to)`
- `add_box(d, b)`, `dup_box(d, id, new_id)`
- `swap_to_mysql(d, id)` (replace the box with `box-defaults.json`'s mysql under the same id)
- `insert_pooler(d, flavor)` (box `bouncer`, links `checkout→bouncer order_store` replacing `checkout→pg`, plus `bouncer→pg upstream`)
- `set_store_strategy_pg(d, s)` (swap preset 08's stock store to `pg` with strategy `s`; drop kv links)
- `swap_to_tidb_serializable(d)` (pg → box-defaults' distributed_sql with flavor `tidb{tso_time constant 500 µs}`, isolation `serializable`)

  Each case's expected message is the first error after its mutation. If a helper's mutation trips an earlier rule, adjust the helper, never the message.

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test validate`. Expected: FAIL. The preset files are missing, and `validate` rejects the new kinds' links with "… link to … not allowed".
- [ ] **Step 3: Implement.**
  - Write `capabilities.rs`. Before filling `source`, check each row's `SKIP LOCKED` and isolation claims against the vendor docs (`npx ctx7@latest` or the official manuals). Wherever a doc contradicts the matrix above, follow the doc and report it under "Rulings needed".
  - Write `values.rs`.
  - Extend `validate.rs`: kinds, `ROLE_TABLE`, rules 1–13 in the listed order, topology building, resolution through poolers.
  - Add the `MODELLED` gate to `lib.rs::parse_and_validate`.
  - Make the mechanical `topo.stores` call-site changes (`.0` → `.box_ix`, `.1.strategy` → `.cfg.strategy()`, `.1.isolation` → `.cfg.isolation()`, the `PostgresConfig` field reads through a `StoreCfg::Postgres` match).
  - Write the preset JSON and `box-defaults.json` from D25.
- [ ] **Step 4: Verify.**
  - Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS. P2a's validation tests pass (except the one rewritten case), and the P2a goldens are byte-identical.
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check testdata/flashsale`. Expected: exit 0.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Refactor: `sql/` module, per-SKU row layouts and claims, lock modes (no behaviour change)

**Files:**
- Move: `sims/flashsale/model/src/postgres.rs` → `src/sql/mod.rs`
- Create: `src/sql/programs.rs`, `src/sql/flavor.rs`, `src/stock.rs`
- Modify: `src/locks.rs`, `src/entities.rs` (`Txn` gains `store: u16`, `row: u32`; `Order` gains `row: u32`, `refunds: u8`), `src/model.rs`, `src/lib.rs`, `tests/common/mod.rs`
- Test: unit tests in `stock.rs` and `locks.rs`. Every existing test and the P2a goldens are the regression proof.

**Interfaces:**
- Consumes: `Topology`, `StoreCfg` (Task 3).
- Produces:
  - **`sql/programs.rs`:** `pub(crate) enum Step` (P2a's, plus the variants later tasks add) and `pub(crate) fn program(s: &StockStrategy, kind: TxnKind) -> &'static [Step]`. Unknown strategy/kind pairs are `unreachable!`, because validation refuses them.
  - **`sql/flavor.rs`:** `pub(crate) struct Rules { pub snapshot_reads: bool, pub locking_reads_current: bool, pub rr_conflict_aborts: bool, pub gap_locks: bool, pub shared_plain_reads: bool }` and `pub(crate) fn rules(cfg: &StoreCfg) -> Rules`.
    - Task 4 fills only Postgres: RC `{false, true, false, false, false}`; RR/SER `{true, false, true, false, false}`. These reproduce P2a exactly.
    - Later tasks add the other rows.
  - **`stock.rs`:**
    - `pub(crate) enum Layout { Single, Units, Buckets(u32) }`
    - `pub(crate) struct StockTable { pub rows: Vec<Row>, pub locks: Vec<RowLock>, sku_first: Vec<u32>, sku_len: Vec<u32>, pub truth: Vec<SkuTruth> }`
    - Methods: `pub fn new(skus: &[Sku], layout: Layout, lock_waiters: usize) -> Self`, `pub fn rows_of(&self, sku: usize) -> std::ops::Range<u32>`, `pub fn sku_of(&self, row: u32) -> usize`, `pub fn claim(&mut self, sku: usize)` (`true_remaining -= 1; orders_created += 1`), `pub fn release(&mut self, sku: usize)` (`true_remaining += 1`), `pub fn row_sum(&self, sku: usize) -> i64`
    - `SkuTruth` moves here unchanged.
    - `Db` holds `stock: StockTable` instead of `rows`/`locks`/`skus`. `Db::stock_view(sku)` reports `row_value = row_sum(sku)`.
  - **`locks.rs`:**
    - `pub enum LockMode { Shared, Exclusive }`
    - `RowLock::request_mode(&mut self, txn: u32, mode: LockMode) -> bool` (granted now?). `request(txn)` stays as `request_mode(txn, Exclusive)`.
    - `RowLock::holders(&self) -> &[u32]`, `RowLock::waiters(&self) -> usize`.
    - Shared holders coexist. An exclusive request waits for every other holder. A sole shared holder upgrading is granted at once. Grants stay FIFO: a shared request behind a waiting exclusive waits.
  - **Txn/row plumbing:** every former `SKU` row access goes through `txn.row` (set at `begin_txn` from the purchase's chosen row; the single layout's row 0 for SKU 0) and `stock.sku_of(row)`. `const SKU` is gone.
  - **Test builders** (`tests/common/mod.rs`, kept for every later task):
    - `pub fn design(boxes: Vec<Value>, links: &[(&str, &str, &str)]) -> Value`
    - `pub fn checkout_box(id: &str) -> Value` (tiny()'s checkout config)
    - `pub fn pg_box(id: &str, strategy: Value, isolation: &str) -> Value` (tiny()'s pg config)
    - `pub fn store_run(store: Value, count: u32, stock: u64, window_ms: u32) -> Run`: `[buyers, checkout, <store>]`, `buyers→checkout http`, `checkout→<store id> stock_store`, `scenario(count, stock, window_ms)`, seed `000000000000002a`, 60 s
    - `pub fn counter(r: &Run, id: &str) -> u64` (0 if absent)
    - `pub fn gauge_last(r: &Run, id: &str) -> Option<f64>` (the newest bucket that has it)

- [ ] **Step 1: Write the failing unit tests:**

```rust
// stock.rs
#[test] fn layouts_map_rows_to_skus() {
    let skus = [sku("a", 10), sku("b", 3)];
    let t = StockTable::new(&skus, Layout::Buckets(4), 0);
    assert_eq!((t.rows_of(0), t.rows_of(1)), (0..4, 4..8));
    assert_eq!(t.rows[0..4].iter().map(|r| r.value).collect::<Vec<_>>(), [3, 3, 2, 2]);
    assert_eq!(t.rows[4..8].iter().map(|r| r.value).collect::<Vec<_>>(), [1, 1, 1, 0]);
    assert_eq!((t.sku_of(5), t.row_sum(0)), (1, 10));
    let u = StockTable::new(&skus, Layout::Units, 0);
    assert_eq!((u.rows_of(1), u.rows[12].value), (10..13, 1));
}
// locks.rs
#[test] fn shared_locks_coexist_and_exclusive_waits() {
    let mut l = RowLock::new(4);
    assert!(l.request_mode(1, LockMode::Shared) && l.request_mode(2, LockMode::Shared));
    assert!(!l.request_mode(3, LockMode::Exclusive));
    assert!(!l.request_mode(4, LockMode::Shared)); // FIFO behind the waiting X
    assert_eq!((l.holders(), l.waiters()), (&[1, 2][..], 2));
}
#[test] fn sole_sharer_upgrades_at_once() {
    let mut l = RowLock::new(1);
    assert!(l.request_mode(1, LockMode::Shared));
    assert!(l.request_mode(1, LockMode::Exclusive));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --lib`. Expected: FAIL to compile (`StockTable`, `LockMode` undefined).
- [ ] **Step 3: Implement the move and the interfaces.** Keep every event, every draw and the scheduling order as they are, so behaviour is unchanged.
- [ ] **Step 4: Verify.** Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected:
  - PASS: every P2a integration test, `real.rs` tests and conformance vectors unchanged;
  - the 6 flashsale goldens and both toy goldens match byte for byte.

  If a golden moves, the refactor changed behaviour: find the reordering and fix it, never the golden.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---
### Task 5: MySQL semantics

**Files:**
- Modify: `src/sql/flavor.rs` (MySQL rows), `src/sql/mod.rs` (S-lock reads, the upgrade deadlock, gap/insert-intention locks, the detection cost and the 200 rule, `lock_wait_timeout_ms`), `src/sql/programs.rs` (`CountUserOrders` locking variant), `src/locks.rs` (`GapLocks`), `src/entities.rs`, `src/metrics.rs` (code `deadlock`), `src/model.rs` (`db_error` maps `Deadlock` like `SerializationFailure`), `src/validate.rs` (`MODELLED` + `"mysql"`)
- Test: `sims/flashsale/model/tests/mysql.rs`

**Interfaces:**
- Consumes: `Rules`, `StockTable`, `LockMode` (Task 4); `MysqlConfig` (Task 1).
- Produces:
  - **`rules()` rows for MySQL:**
    - RC: `{snapshot_reads:false, locking_reads_current:true, rr_conflict_aborts:false, gap_locks:false, shared_plain_reads:false}`
    - RR: `{true, true, false, true, false}`
    - SER: `{false, true, false, true, true}`
  - **Gap locks:** `pub(crate) struct GapLocks { held: Vec<(u32 /*buyer*/, u32 /*txn*/)> }` with `take(buyer, txn)`, `others(buyer, txn) -> impl Iterator<Item = u32>`, and `release_txn(txn)`.
    - It is reserved in `init` to the total pool size.
    - *Ponytail:* a linear scan over the live gap locks; index them by buyer if pools grow past ~10k.
  - **Abort reasons:** `AbortReason::Deadlock` → `errors_total{box=<checkout>,code="deadlock"}`, `OutcomeCounts.deadlocks`.
  - **Test helper:** `my_box(id: &str, strategy: Value, isolation: &str) -> Value` = `box-defaults.json`'s mysql with tiny()'s constant times (stmt 300 µs, commit 1 ms) and `max_connections` 100.

- [ ] **Step 1: Write the failing tests** in `tests/mysql.rs`:

```rust
#[test] fn naive_rmw_at_rr_silently_loses_updates() {
    let my = store_run(my_box("db", json!({"kind":"naive_rmw"}), "repeatable_read"), 200, 50, 100);
    let pg = store_run(pg_box("db", json!({"kind":"naive_rmw"}), "repeatable_read"), 200, 50, 100);
    assert_eq!(summary(&my).checks[0].status, CheckStatus::Fail); // oversold
    assert_eq!(counter(&my, r#"errors_total{box="checkout",code="40001"}"#), 0);
    assert_eq!(summary(&pg).checks[0].status, CheckStatus::Pass);
    assert!(counter(&pg, r#"errors_total{box="checkout",code="40001"}"#) > 0);
}
#[test] fn conditional_update_at_rr_is_correct() {
    let s = summary(&store_run(my_box("db", json!({"kind":"conditional_update"}), "repeatable_read"), 200, 50, 100));
    assert!(s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s.checks);
}
#[test] fn serializable_naive_rmw_deadlocks_instead_of_overselling() {
    let r = store_run_with(my_box("db", json!({"kind":"naive_rmw"}), "serializable"), 200, 50, 100,
        &[("/boxes/1/retry", json!({"max_attempts":5,"backoff":{"kind":"full_jitter","base_ms":1,"cap_ms":20}}))]);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    assert!(counter(&r, r#"errors_total{box="checkout",code="deadlock"}"#) > 0);
}
#[test] fn locking_read_double_click_deadlocks_on_rr_and_races_on_rc() {
    let rr = double_click_with(my_box("db", json!({"kind":"conditional_update"}), "repeatable_read"), "locking_read");
    assert_eq!(counter(&rr, r#"errors_total{box="checkout",code="deadlock"}"#), 1);
    assert_eq!(summary(&rr).checks[3].status, CheckStatus::Pass); // per_user_limit
    for store in [my_box("db", json!({"kind":"conditional_update"}), "read_committed"),
                  pg_box("db", json!({"kind":"conditional_update"}), "read_committed")] {
        let rc = double_click_with(store, "locking_read");
        assert_eq!(summary(&rc).checks[3].value, 1.0); // two orders, one buyer
    }
}
#[test] fn hot_row_waiters_beyond_200_are_deadlock_victims() {
    let wide = [("/boxes/1/threads_per_replica", json!(400)), ("/boxes/1/pool_size", json!(400)),
                ("/boxes/2/max_connections", json!(1000))];
    let on = store_run_with(my_box("db", json!({"kind":"select_for_update"}), "repeatable_read"), 2000, 500, 100, &wide);
    assert!(counter(&on, r#"errors_total{box="checkout",code="deadlock"}"#) > 0);
    let mut off_box = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    off_box["deadlock_detect"] = json!(false);
    let off = store_run_with(off_box, 2000, 500, 100, &wide);
    assert_eq!(counter(&off, r#"errors_total{box="checkout",code="deadlock"}"#), 0);
}
#[test] fn deadlock_check_costs_cpu() {
    let mut cheap = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    let mut dear = cheap.clone();
    cheap["deadlock_check_ns"] = json!(0);
    dear["deadlock_check_ns"] = json!(100_000);
    let p99 = |b| summary(&store_run(b, 400, 100, 100)).latency.p99_ns;
    assert!(p99(dear) > p99(cheap));
}
#[test] fn lock_wait_timeout_bounds_waits_when_detection_off() {
    let mut b = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    b["deadlock_detect"] = json!(false);
    b["lock_wait_timeout_ms"] = json!(10);
    assert!(counter(&store_run(b, 400, 100, 50), r#"errors_total{box="checkout",code="timeout"}"#) > 0);
}
```

  Add these helpers to `tests/common`, reused by every later task:
  - `store_run_with(store, count, stock, window_ms, patches: &[(&str, Value)]) -> Run` (`store_run` plus `set` patches on the design);
  - `double_click_with(store: Value, check: &str) -> Run`: P2a's `double_click_run(false)` with the given store as `db`, `per_user_limit_check = check` and `per_user_limit: 1`.

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test mysql`. Expected: FAIL, with `"db: mysql is not modelled yet"`.
- [ ] **Step 3: Implement D4** through `rules()`, plus:
  - in `submit`, the S-lock request for plain reads when `shared_plain_reads`;
  - in `on_lock`, the upgrade-deadlock check;
  - `CountUserOrders` taking a gap lock when `gap_locks` and the check is `locking_read`;
  - `InsertOrder` waiting on `GapLocks::others`, with the mutual-wait victim rule;
  - the pre-wait detection core time (a CPU service before the txn joins the lock queue);
  - the 200 rule;
  - `lock_wait_timeout_ms` folded into `arm_wait_timeout`.

  A gap-lock wait is a lock wait: it emits `LockWait`/`LockAcquire` with the order's SKU and is cancelled by `wait_timeout`.
- [ ] **Step 4: Verify.** Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS, with the P2a goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Row per unit with `SKIP LOCKED`

**Files:**
- Modify: `src/sql/programs.rs` (`ClaimSkipLocked`, `MarkReserved`, `MarkFree`; purchase and restore programs for `RowPerUnit`), `src/sql/mod.rs`, `src/locks.rs` (`first_unlocked`, `first_locked_by_other`), `src/stock.rs` (unit status: free, reserved or sold)
- Test: `sims/flashsale/model/tests/row_per_unit.rs`

**Interfaces:**
- Consumes: `Layout::Units` and `rows_of` (Task 4).
- Produces:
  - `StockTable::unit_status(row) -> UnitStatus { Free, Reserved, Sold }`; a unit row's `value` is 1 when free, else 0.
  - `fn first_free_unlocked(&self, sku) -> Option<u32>` and `fn first_free_locked(&self, sku) -> Option<u32>` on `Db`.
  - `Order.row` is the claimed unit.
  - The confirm program marks the unit `Sold`. Restore and expiry mark it `Free`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn rpu(on_empty: &str) -> Value { pg_box("db", json!({"kind":"row_per_unit","on_empty":on_empty}), "read_committed") }

#[test] fn skip_locked_has_no_hot_lock() {
    let r = store_run(rpu("wait_locked"), 400, 100, 200);
    let sfu = store_run(pg_box("db", json!({"kind":"select_for_update"}), "read_committed"), 400, 100, 200);
    let s = summary(&r);
    assert!(s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s.checks);
    let w = |r: &Run| counter(r, r#"lock_waits_total{box="db"}"#);
    assert!(w(&r) * 10 < w(&sfu), "{} vs {}", w(&r), w(&sfu));
}
#[test] fn sold_out_on_empty_undersells_at_the_tail() {
    let s = summary(&store_run(rpu("sold_out"), 400, 20, 50));
    let c = &s.checks[1];
    assert!(c.value > 0.0);
    assert_eq!(c.witnesses[0].iter().map(|id| kind_name(&s.witness_events, *id)).collect::<Vec<_>>(), ["read", "rejected"]);
}
#[test] fn wait_locked_never_undersells_from_locks() {
    assert_eq!(summary(&store_run(rpu("wait_locked"), 400, 20, 50)).checks[1].status, CheckStatus::Pass);
}
#[test] fn failed_payments_free_their_units() {
    let r = run(&request(with_pay(design(vec![buyers(), checkout_box("checkout"), rpu("wait_locked")],
        &[("buyers","checkout","http"),("checkout","db","stock_store")]), 1_000_000, 1.0, 2000),
        scenario(50, 20, 100), "000000000000002a", 60_000));
    let v = r.engine.model().stock_view(0);
    assert_eq!((v.row_value, v.true_remaining), (20, 20));
}
```

  `buyers()` is `json!({"id":"buyers","kind":"buyers"})`. Add it to `tests/common` if it is missing.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test row_per_unit`. Expected: FAIL (the `RowPerUnit` program is `unreachable!`).
- [ ] **Step 3: Implement D5.** On grant, `ClaimSkipLocked` re-runs the scan (`wait_locked`). Its `Read` event carries `value` = the number of free units it saw unlocked. A PG RR grant on a row changed since the snapshot → 40001 (reuse `rr_conflict` per row).
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Bucketed stock

**Files:**
- Modify: `src/sql/programs.rs` (`ProbeDecrement`), `src/sql/mod.rs` (the probe loop and the start-bucket draw), `src/model.rs` (`init` takes `box/{store}/bucket` only for bucketed stores)
- Test: `sims/flashsale/model/tests/bucketed.rs`

**Interfaces:**
- Consumes: `Layout::Buckets(n)` (Task 4).
- Produces:
  - `Txn.probe: u16` (probes done).
  - `Order.row` is the bucket that gave the unit.
  - Restore increments that bucket.

- [ ] **Step 1: Write the failing tests:**

```rust
fn bucketed(probes: u32) -> Value { pg_box("db", json!({"kind":"bucketed","buckets":8,"probes":probes}), "read_committed") }

#[test] fn one_probe_undersells_on_uneven_drain() {
    let s = summary(&store_run(bucketed(1), 400, 40, 200));
    assert_eq!((s.checks[0].status, s.checks[1].status), (CheckStatus::Pass, CheckStatus::Fail));
    let w = &s.checks[1].witnesses[0];
    assert_eq!((kind_name(&s.witness_events, w[0]), kind_name(&s.witness_events, w[1])), ("read", "rejected"));
}
#[test] fn full_probes_never_undersell() {
    let r = store_run(bucketed(8), 400, 40, 200);
    assert_eq!(summary(&r).checks[1].status, CheckStatus::Pass);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 40);
}
#[test] fn buckets_cut_lock_waits() {
    let w = |b| counter(&store_run(b, 400, 100, 100), r#"lock_waits_total{box="db"}"#);
    assert!(w(bucketed(8)) < w(pg_box("db", json!({"kind":"conditional_update"}), "read_committed")));
}
#[test] fn bucket_draws_leave_buyer_plans_alone() {
    let a = store_run(bucketed(1), 100, 40, 100);
    let b = store_run(pg_box("db", json!({"kind":"conditional_update"}), "read_committed"), 100, 40, 100);
    assert_eq!(a.engine.model().buyer_plans(), b.engine.model().buyer_plans());
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test bucketed`. Expected: FAIL.
- [ ] **Step 3: Implement D6.** Each probe is an `UpdateDecrementIf` on the probed bucket. An empty bucket releases its lock at once and moves on to the next probe. After the last empty probe, skip to `Commit` as sold out; `observed_truth` is the SKU truth at the last probe.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Group commit (single coalescing writer)

**Files:**
- Create: `src/sql/group_commit.rs`
- Modify: `src/sql/programs.rs` (`GroupDecrement`), `src/sql/mod.rs`, `src/model.rs` (`Event::BatchClose`, trace kind 12), `src/metrics.rs` (`batch_size{box}`)
- Test: `sims/flashsale/model/tests/group_commit.rs`

**Interfaces:**
- Consumes: the row lock, `StockTable::claim` (Task 4).
- Produces:
  - `pub(crate) struct Coalescer { queue: VecDeque<u32 /*txn*/>, open: bool, r#gen: u32, members: Vec<u32> }`, one per (store, SKU), reserved in `init`.
  - `FlashSale::group_enqueue(ctx, t)`, `FlashSale::batch_close(ctx, store, sku, gen)`, `FlashSale::batch_commit(ctx, store, sku)`.
  - The writer is a pseudo-transaction holding the row lock. Use txn id `NONE − 1 − sku` in the lock queue, so it never collides with a slab id.

- [ ] **Step 1: Write the failing tests:**

```rust
fn gc() -> Value { pg_box("db", json!({"kind":"group_commit","max_batch":32,"max_wait_us":500}), "read_committed") }
const WIDE: [(&str, i64); 2] = [("/boxes/1/threads_per_replica", 64), ("/boxes/1/pool_size", 64)];
fn wide() -> Vec<(&'static str, Value)> { WIDE.iter().map(|(p, v)| (*p, json!(v))).collect() }

#[test] fn batches_coalesce_decrements() {
    let r = store_run_with(gc(), 2000, 500, 200, &wide());
    let max_batch = r.buckets.iter().filter_map(|b| b.histograms.get(r#"batch_size{box="db"}"#)).map(|h| h.max_ns).max().unwrap();
    assert!(max_batch > 1);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 500);
}
#[test] fn group_commit_beats_select_for_update() {
    let p99 = |b| summary(&store_run_with(b, 2000, 500, 200, &wide())).latency.p99_ns;
    assert!(p99(gc()) < p99(pg_box("db", json!({"kind":"select_for_update"}), "read_committed")));
}
#[test] fn batch_grants_exactly_the_stock() {
    let r = store_run_with(gc(), 64, 10, 1, &wide());
    let s = summary(&r);
    assert_eq!((r.engine.model().stock_view(0).confirmed, s.checks[1].status), (10, CheckStatus::Pass));
}
#[test] fn queued_member_times_out_and_run_finishes() {
    let mut p = wide();
    p.push(("/boxes/1/db_timeout_ms", json!(1)));
    let mut b = gc();
    b["strategy"]["max_wait_us"] = json!(5000);
    let r = store_run_with(b, 200, 50, 10, &p);
    assert!(counter(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0 && !r.summary.truncated);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test group_commit`. Expected: FAIL.
- [ ] **Step 3: Implement D7.** A per-user unique check inside the batch reuses `InsertOrder`'s D9 test, per member, at the batch commit. Members end through the normal `free(t, a, End::Committed(..))` path, so the request flow is untouched.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Distributed SQL (YugabyteDB, TiDB)

**Files:**
- Modify: `src/sql/flavor.rs` (DSQL rows), `src/sql/mod.rs` (per-node cores, the Raft wait, the TSO server), `src/model.rs` (`Event::RaftDone` 13 and `Event::TsoDone` 14; `init` builds `nodes × cores_per_node` servers plus one TSO server for TiDB), `src/validate.rs` (`MODELLED` + `"distributed_sql"`)
- Test: `sims/flashsale/model/tests/distributed_sql.rs`

**Interfaces:**
- Consumes: `rules()`, `Store` (Task 4).
- Produces:
  - `Store` gains `nodes: Vec<Servers>`, `tso: Option<Servers>` and `raft: Option<Dist>`.
  - Statement placement: `fn node_of(&self, store, row_or_order: u32) -> usize`.
  - `rules()` rows:
    - Yugabyte = Postgres rows, with RC mapped to RR unless `read_committed_enabled`;
    - TiDB = MySQL's RC/RR rows.
  - Test helper: `dsql(flavor: Value, strategy: Value, isolation: &str) -> Value` = `box-defaults.json`'s `distributed_sql` with constant times (stmt 500 µs, commit 1 ms, raft 2 ms), id `db`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn yb(rc_flag: bool) -> Value { json!({"kind":"yugabyte","read_committed_enabled":rc_flag}) }
fn first_second_confirmed(r: &Run) -> u64 {
    r.buckets.iter().take(10).map(|b| b.counters.get(r#"orders_confirmed_total{sku="sku-0"}"#).copied().unwrap_or(0)).sum()
}
#[test] fn raft_rtt_caps_hot_row_commits() {
    let mut b = dsql(yb(false), json!({"kind":"conditional_update"}), "repeatable_read");
    b["raft_rtt"] = json!({"kind":"constant","ns":10_000_000});
    let r = store_run_with(b, 1000, 1000, 100, &wide());
    assert!(first_second_confirmed(&r) <= 100, "{}", first_second_confirmed(&r)); // ≤ 1 s / 11.3 ms
}
#[test] fn bucketed_spreads_across_leaders() {
    let single = store_run_with(dsql(yb(false), json!({"kind":"conditional_update"}), "repeatable_read"), 1000, 1000, 100, &wide());
    let spread = store_run_with(dsql(yb(false), json!({"kind":"bucketed","buckets":9,"probes":9}), "repeatable_read"), 1000, 1000, 100, &wide());
    assert!(first_second_confirmed(&spread) > 2 * first_second_confirmed(&single));
}
#[test] fn yugabyte_rc_needs_its_flag() {
    let off = store_run(dsql(yb(false), json!({"kind":"naive_rmw"}), "read_committed"), 200, 50, 100);
    assert!(counter(&off, r#"errors_total{box="checkout",code="40001"}"#) > 0);
    assert_eq!(summary(&off).checks[0].status, CheckStatus::Pass);
    let on = store_run(dsql(yb(true), json!({"kind":"naive_rmw"}), "read_committed"), 200, 50, 100);
    assert_eq!(summary(&on).checks[0].status, CheckStatus::Fail);
}
#[test] fn tidb_rr_loses_updates_like_mysql() {
    let tidb = json!({"kind":"tidb","tso_time":{"kind":"constant","ns":500000}});
    let r = store_run(dsql(tidb, json!({"kind":"naive_rmw"}), "repeatable_read"), 200, 50, 100);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Fail);
    assert_eq!(counter(&r, r#"errors_total{box="checkout",code="40001"}"#), 0);
}
#[test] fn tidb_tso_is_a_shared_dependency() {
    let p50 = |ns: u64| summary(&store_run(dsql(json!({"kind":"tidb","tso_time":{"kind":"constant","ns":ns}}),
        json!({"kind":"conditional_update"}), "repeatable_read"), 50, 50, 1000)).latency.p50_ns;
    assert!(p50(5_000_000) >= p50(0) + 5_000_000);
}
```

  Move `wide()` into `tests/common` (it is used here and in Task 8).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test distributed_sql`. Expected: FAIL (`"db: distributed_sql is not modelled yet"`).
- [ ] **Step 3: Implement D8.** The commit's core time is followed by a `RaftDone` wait. The row lock and the visible change move at `RaftDone`, so truth and claims change there. TiDB: a txn's first statement waits for `TsoDone` before it is submitted.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: NoSQL (DynamoDB, Cassandra LWT)

**Files:**
- Create: `src/nosql.rs`
- Modify: `src/sql/flavor.rs` (the NoSQL autocommit rule), `src/sql/programs.rs` (NoSQL programs: `naive_rmw` = `Read, App, PutLiteral(-1), PutOrder`; `optimistic` = `Read, App, PutIfVersion(-1), PutOrder`; `conditional_update` = `App, PutDecrementIf, PutOrder`; bucketed probes; restore = `PutIncrement, SetOrder`), `src/sql/mod.rs`, `src/metrics.rs` (codes `throttled`, `cas_timeout`), `src/validate.rs` (`MODELLED` + `"nosql"`)
- Test: `sims/flashsale/model/tests/nosql.rs`

**Interfaces:**
- Consumes: `StockTable`, the pipeline (Task 4).
- Produces:
  - `pub(crate) struct ItemBuckets { tokens_milli: Vec<u64>, last_ns: Vec<u64>, rate: u32 }` with `fn take(&mut self, row: u32, now: u64) -> bool`. Integer refill: `tokens += (now − last) × rate / 1e9` in milli-tokens, capped at `rate × 1000`.
  - `pub(crate) struct LwtQueue { per_row: Vec<VecDeque<u32>> }` with `fn contenders(&self, row) -> u32`.
  - `AbortReason::Throttled` and `AbortReason::CasTimeout`, both retryable through `db_error` with the checkout `retry` policy.
  - Test helper: `ddb(item_wcu: u32, strategy: Value) -> Value` and `lwt(cas_timeout_ms: u32) -> Value` (`box-defaults.json`'s nosql with `op_time` constant 3 ms, rtt constant 1 ms, rounds 4), id `db`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn retrying() -> Vec<(&'static str, Value)> {
    vec![("/boxes/1/retry", json!({"max_attempts":3,"backoff":{"kind":"exponential","base_ms":50,"cap_ms":500}}))]
}
#[test] fn dynamodb_hot_item_throttles_at_item_wcu() {
    let r = store_run_with(ddb(100, json!({"kind":"conditional_update"})), 2000, 2000, 1000, &retrying());
    assert!(counter(&r, r#"errors_total{box="checkout",code="throttled"}"#) > 0);
    assert!(first_second_confirmed(&r) <= 200); // 100/s + a 100-token burst
}
#[test] fn bucketed_items_multiply_throughput() {
    let one = store_run_with(ddb(100, json!({"kind":"conditional_update"})), 2000, 2000, 1000, &retrying());
    let ten = store_run_with(ddb(100, json!({"kind":"bucketed","buckets":10,"probes":10})), 2000, 2000, 1000, &retrying());
    assert!(first_second_confirmed(&ten) > 2 * first_second_confirmed(&one));
}
#[test] fn dynamodb_naive_rmw_loses_updates() {
    assert_eq!(summary(&store_run(ddb(100_000, json!({"kind":"naive_rmw"})), 200, 50, 100)).checks[0].status, CheckStatus::Fail);
}
#[test] fn cassandra_lwt_contention_is_superlinear() {
    let p99 = |n: u32| summary(&store_run_with(lwt(60_000), n, 10_000, 10, &wide())).latency.p99_ns;
    assert!(p99(200) > 10 * p99(20), "{} vs {}", p99(200), p99(20));
}
#[test] fn cas_timeout_leaks_units() {
    let r = store_run_with(lwt(50), 400, 10_000, 10, &wide());
    assert!(counter(&r, r#"errors_total{box="checkout",code="cas_timeout"}"#) > 0);
    let v = r.engine.model().stock_view(0);
    assert!(v.row_value < v.true_remaining, "{v:?}");
}
```

  Move `first_second_confirmed` into `tests/common` (it is used here and in Task 9).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test nosql`. Expected: FAIL.
- [ ] **Step 3: Implement D9.** NoSQL statements take no row lock. Their FIFO is the item's queue (DynamoDB) or the `LwtQueue` (Cassandra). Each write's effect and claim apply at the statement's completion. A timed-out CAS answers the client through the `WaitTimeout` path and leaves its entry queued, flagged orphan. When the entry applies, it decrements the row and records no claim.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Connection pooler

**Files:**
- Create: `src/pooler.rs`
- Modify: `src/model.rs` (`connect` routes through the pooler's client gate; `begin_txn` takes a server connection), `src/sql/mod.rs` (server-connection release at commit and abort), `src/resources.rs` (reuse `Gate`/`Pool`), `src/metrics.rs` (`pool_wait_ns`, `server_connections`, `client_connections` for poolers only), `src/validate.rs` (`MODELLED` + `"connection_pooler"`)
- Test: `sims/flashsale/model/tests/pooler.rs`

**Interfaces:**
- Consumes: `PoolerTopo`, `CheckoutTopo.pooler` (Task 3); `Gate`, `Pool` (P2a `resources.rs`).
- Produces:
  - `pub(crate) struct Pooler { client_gate: Gate, servers: Pool, mode: PoolMode, pinned: Vec<u32 /*client conn → server or NONE*/>, pin: Xoshiro256PlusPlus }`.
  - `FlashSale::server_acquire(ctx, t) -> bool` (granted now); a queued txn resumes on release.
  - `PoolerView { server_open: u32, clients_open: u32, waiting: u32 }` via `FlashSale::pooler_view(p) -> PoolerView`.
  - Test helper: `pooled(flavor: &str, mode: &str, pool_size: u32, pin_prob: f64, upstream: Value) -> (Vec<Value>, Vec<(&'static str, &'static str, &'static str)>)` builds `[buyers, checkout (replicas 4, threads 32, pool 32), bouncer, upstream]` with links `checkout→bouncer stock_store` and `bouncer→<upstream> upstream`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn pg20() -> Value { let mut b = pg_box("db", json!({"kind":"conditional_update"}), "read_committed"); b["max_connections"] = json!(20); b }
fn go(boxes: Vec<Value>, links: &[(&str, &str, &str)]) -> Run {
    run(&request(design(boxes, links), scenario(2000, 500, 200), "000000000000002a", 60_000))
}
#[test] fn transaction_mode_multiplexes_connections() {
    let (b, l) = pooled("pgbouncer", "transaction", 10, 0.0, pg20());
    let r = go(b, &l);
    assert_eq!(counter(&r, r#"errors_total{box="checkout",code="too_many_clients"}"#), 0);
    assert!(gauge_last(&r, r#"server_connections{box="bouncer"}"#).unwrap() <= 10.0);
    assert!(r.buckets.iter().any(|x| x.histograms.contains_key(r#"pool_wait_ns{box="bouncer"}"#)));
    let direct = go(vec![buyers(), wide_checkout(), pg20()], &[("buyers","checkout","http"),("checkout","db","stock_store")]);
    assert!(counter(&direct, r#"errors_total{box="checkout",code="too_many_clients"}"#) > 0);
}
#[test] fn session_mode_ties_a_server_to_each_client() {
    let (b, l) = pooled("pgbouncer", "session", 10, 0.0, pg20());
    assert!(counter(&go(b, &l), r#"errors_total{box="checkout",code="timeout"}"#) > 0);
}
#[test] fn pinning_loses_multiplexing() {
    let waits = |pin: f64| { let (b, l) = pooled("proxysql", "transaction", 10, pin, my_box("db", json!({"kind":"conditional_update"}), "read_committed"));
        counter(&go(b, &l), r#"errors_total{box="checkout",code="timeout"}"#) };
    assert!(waits(1.0) > waits(0.0));
}
#[test] fn pooler_beyond_max_connections_surfaces_and_finishes() {
    let (b, l) = pooled("pgbouncer", "transaction", 50, 0.0, pg20());
    let r = go(b, &l);
    assert!(counter(&r, r#"errors_total{box="checkout",code="too_many_clients"}"#) > 0);
    assert!(!r.summary.truncated);
    assert_eq!(r.engine.model().outcome_counts().unresolved_attempts, 0);
}
#[test] fn client_gate_refuses_beyond_max_client_conn() {
    let (mut b, l) = pooled("pgbouncer", "transaction", 10, 0.0, pg20());
    b[2]["max_client_conn"] = json!(8);
    assert!(counter(&go(b, &l), r#"errors_total{box="checkout",code="too_many_clients"}"#) > 0);
}
```

  - `wide_checkout()` = `checkout_box("checkout")` with replicas 4, threads 32 and pool 32.
  - If `FlashSale::outcome_counts() -> OutcomeCounts` is not already public, add it.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test pooler`. Expected: FAIL.
- [ ] **Step 3: Implement D10.** Without a pooler, the code path is P2a's.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Read replicas with lag, and the checkout stock pre-check

**Files:**
- Create: `src/replica.rs`
- Modify: `src/sql/mod.rs` (schedule applies at stock-row commits), `src/model.rs` (`Event::ReplicaApply` 15; `stock_check` before `connect`), `src/metrics.rs` (`replica_lag_ns` only with replication)
- Test: `sims/flashsale/model/tests/replicas.rs`

**Interfaces:**
- Consumes: `Replication`, `StockCheck` (Task 1); the commit hook in `sql/mod.rs`.
- Produces:
  - `pub(crate) struct Replicas { copies: Vec<Vec<i64> /*per replica, per row*/>, last_apply_ns: Vec<u64>, streams: Vec<Xoshiro256PlusPlus>, rr: u32 }`.
  - `FlashSale::replica_value(store: usize, replica: usize, sku: usize) -> i64` (pub, the sum over the SKU's rows).
  - `FlashSale::stock_check(ctx, a)`: holds the thread for one `stmt_time` sample, then reads and decides as in D11.

- [ ] **Step 1: Write the failing tests:**

```rust
fn replicated(lag: Value) -> Value {
    let mut b = pg_box("db", json!({"kind":"conditional_update"}), "read_committed");
    b["replication"] = json!({"kind":"async","replicas":1,"lag":lag}); b
}
fn checked(store: Value, check: &str) -> Run {
    let mut d = with_pay(design(vec![buyers(), checkout_box("checkout"), store],
        &[("buyers","checkout","http"),("checkout","db","stock_store")]), 1_000_000, 0.5, 2000);
    set(&mut d, "/boxes/1/stock_check", json!(check));
    run(&request(d, scenario(400, 50, 4000), "000000000000002a", 60_000))
}
#[test] fn replica_precheck_undersells_after_restores() {
    let s = summary(&checked(replicated(json!({"kind":"constant","ns":500_000_000})), "replica"));
    let c = &s.checks[1];
    assert!(c.value > 0.0);
    let read = s.witness_events.iter().find(|e| e.id == c.witnesses[0][0]).unwrap();
    assert_eq!(read.box_id.as_str(), "db");
}
#[test] fn primary_precheck_is_exact() {
    assert_eq!(summary(&checked(replicated(json!({"kind":"constant","ns":500_000_000})), "primary")).checks[1].status, CheckStatus::Pass);
}
#[test] fn lag_gauge_and_in_order_applies() {
    let r = checked(replicated(json!({"kind":"constant","ns":500_000_000})), "replica");
    assert_eq!(gauge_last(&r, r#"replica_lag_ns{box="db"}"#), Some(500_000_000.0));
    let e = checked(replicated(json!({"kind":"exponential","mean_ns":50_000_000})), "replica");
    assert_eq!(e.engine.model().replica_value(0, 0, 0), e.engine.model().stock_view(0).row_value);
}
#[test] fn no_replication_registers_no_gauge() {
    let r = store_run(pg_box("db", json!({"kind":"conditional_update"}), "read_committed"), 50, 10, 100);
    assert!(r.buckets.iter().all(|b| !b.gauges.keys().any(|k| k.starts_with("replica_lag_ns"))));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test replicas`. Expected: FAIL.
- [ ] **Step 3: Implement D11.** The `ReplicaApply` value is the row's value after the commit. Applies are scheduled at `max(commit + lag, last_apply_ns[replica])`, so they stay in order.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Lock strategies (Redis `SET NX PX` with the GC-pause pitfall, Postgres advisory locks) and the KV command server

**Files:**
- Create: `src/kv.rs` (the single-threaded command server and lock commands; Task 14 extends it)
- Modify: `src/sql/programs.rs` (`RedisLock` and `AdvisoryLock` programs: `AcquireKvLock`, `AdvisoryLock`, `AdvisoryUnlock`, `ReleaseKvLock`), `src/sql/mod.rs` (the advisory FIFO lock per SKU; fencing checks at the stock `UPDATE`; session-lock ownership by server connection), `src/model.rs` (`gc_pause` on `App`; `Event::LockExpire` 16; `Event::KvDone` 17 is introduced here and Task 14 reuses it), `src/metrics.rs` (code `fencing`), `src/validate.rs` (`MODELLED` + `"cache_kv"`, plus a temporary gate in `parse_and_validate`: `"{id}: cache_kv as a stock store is not modelled yet"`, which Task 14 removes)
- Test: `sims/flashsale/model/tests/locks.rs`

**Interfaces:**
- Consumes: the pooler server connections (Task 11) for lock ownership.
- Produces:
  - **`kv.rs`:**
    - `pub(crate) struct Kv { server: Servers /*1 core*/, cmds: Slab<KvCmd>, stream: Xoshiro256PlusPlus, values: Vec<i64> /*per sku*/, locks: Vec<KvLock> /*per sku*/, tokens: u32 }`
    - `pub(crate) enum KvOp { SetNx { sku: u16, ttl_ns: u64 }, CompareDel { sku: u16, token: u32 } }` (Task 14 adds more)
    - `FlashSale::kv_send(ctx, kv: usize, a: u32, op: KvOp)`. The reply comes back as `Effect::KvReply { attempt, reply: KvReply }`, with `KvReply { Ok(i64), Busy }`.
  - **Pause:** `FlashSale::gc_pause_ns(&mut self, c: usize) -> u64`, which draws from `box/{checkout}/gc` only when `gc_pause` is `pauses`.
  - **Abort:** `AbortReason::Fencing`, retryable like 40001.

- [ ] **Step 1: Write the failing tests:**

```rust
fn kv_box() -> Value { json!({"id":"kv","kind":"cache_kv","flavor":"valkey","cmd_time":{"kind":"constant","ns":20000},
    "script_time":{"kind":"constant","ns":50000},"strategy":{"kind":"lua_reservation"}}) }
fn locked(strategy: Value, pause: Option<Value>) -> Run {
    let mut co = checkout_box("checkout");
    co["retry"] = json!({"max_attempts":10,"backoff":{"kind":"full_jitter","base_ms":1,"cap_ms":20}});
    if let Some(p) = pause { co["gc_pause"] = p; }
    run(&request(design(vec![buyers(), co, pg_box("db", strategy, "read_committed"), kv_box()],
        &[("buyers","checkout","http"),("checkout","db","stock_store"),("checkout","kv","lock_backend")]),
        scenario(200, 50, 2000), "000000000000002a", 60_000))
}
fn pause() -> Option<Value> { Some(json!({"kind":"pauses","prob":1.0,"duration":{"kind":"constant","ns":200_000_000}})) }

#[test] fn redis_lock_without_pauses_is_correct() {
    assert_eq!(summary(&locked(json!({"kind":"redis_lock","ttl_ms":1000,"fencing":false}), None)).checks[0].status, CheckStatus::Pass);
}
#[test] fn gc_pause_past_ttl_oversells_without_fencing() {
    let s = summary(&locked(json!({"kind":"redis_lock","ttl_ms":50,"fencing":false}), pause()));
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    assert!(!s.checks[0].witnesses.is_empty());
}
#[test] fn fencing_tokens_stop_the_oversell() {
    let r = locked(json!({"kind":"redis_lock","ttl_ms":50,"fencing":true}), pause());
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    assert!(counter(&r, r#"errors_total{box="checkout",code="fencing"}"#) > 0);
}
#[test] fn advisory_xact_lock_is_correct() {
    let r = store_run(pg_box("db", json!({"kind":"advisory_lock","scope":"transaction"}), "read_committed"), 200, 50, 2000);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
}
#[test] fn session_advisory_lock_leaks_behind_a_transaction_pooler() {
    let adv = || pg_box("db", json!({"kind":"advisory_lock","scope":"session"}), "read_committed");
    let (b, l) = pooled("pgbouncer", "transaction", 4, 0.0, adv());
    let leaky = run(&request(design(b, &l), scenario(200, 50, 2000), "000000000000002a", 60_000));
    assert!(counter(&leaky, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(leaky.engine.model().stock_view(0).confirmed < 50);
    let direct = store_run(adv(), 200, 50, 2000);
    assert_eq!(counter(&direct, r#"errors_total{box="checkout",code="timeout"}"#), 0);
    assert_eq!(direct.engine.model().stock_view(0).confirmed, 50);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test locks`. Expected: FAIL.
- [ ] **Step 3: Implement D12 and the D22 `gc_pause`.**
  - `LockExpire` is scheduled at `acquire + ttl`, carrying the token. It frees the kv lock only if that token still holds it, and emits `LockExpired`.
  - `CompareDel` with a stale token is a no-op that replies `Ok(0)`.
  - With fencing, the stock `UPDATE` compares the attempt's token with `row.max_token`. It aborts with `Fencing` when the token is smaller, and otherwise raises `row.max_token`.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical (no P2a design has `gc_pause`, so no draw happens).
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---
### Task 14: Cache/KV as the stock store (Lua, DECR, the Memcached clamp), replication, and failover faults

**Files:**
- Modify: `src/kv.rs` (stock values, `Eval`/`Decr`/`Incr`/`Set` ops, replication, failover), `src/model.rs` (the kv-stock checkout path: reserve → order txn on `db` → respond, with compensation; `Event::KvReplicate` 18, `Event::FaultFire` 19), `src/sql/programs.rs` (`ORDER_ONLY`: `InsertOrder, Commit`; `RESTORE_ORDER_ONLY`: `SetOrder, Commit`), `src/truth.rs` (`SkuOutcome.cache_value`), `src/metrics.rs` (kv counters; `queue_depth{box=<kv>}` and `stock_drift{sku}` only for kv stock; `failover_lost_writes_total`), `src/validate.rs` (remove the Task 13 stock-store gate)
- Create: `src/faults.rs`
- Test: `sims/flashsale/model/tests/kv.rs`

**Interfaces:**
- Consumes: `Kv`, `KvOp`, `Effect::KvReply` (Task 13); `StockTable::claim/release` (Task 4); `FaultTopo` (Task 3).
- Produces:
  - `KvOp` gains `Reserve { sku: u16 }` (Lua), `Decr { sku: u16 }`, `Incr { sku: u16 }` (a script `INCR`, used for restores and compensation) and `SetStock { sku: u16, value: i64 }` (reconciler).
  - `Kv` gains `replicas: Vec<KvReplica { values: Vec<i64>, applied_seq: u64, last_apply_ns: u64, stream }>` and `write_seq: u64`.
  - `FlashSale::kv_failover(ctx, kv)`.
  - `faults.rs`: `pub(crate) fn schedule(ctx: &mut Ctx<Event>, faults: &[FaultTopo])` and `FlashSale::fire_fault(ctx, ix)`.
  - `KvView { value: i64, lost_writes: u64, queued: u32 }` via `FlashSale::kv_view(kv: usize, sku: usize) -> KvView`.
  - Test helpers:
    - `kv_stock(flavor: &str, strategy: Value, lag_ns: Option<u64>) -> Value` (id `kv`, constant `cmd_time` 20 µs, `script_time` 50 µs; `lag_ns` → `replication async {1, constant}`);
    - `kv_run(kv: Value, scen: Value) -> Run` (`[buyers, checkout, kv, pg("db", conditional_update, rc)]`, links `buyers→checkout http`, `checkout→kv stock_store`, `checkout→db order_store`, seed 0x2a, 60 s).

- [ ] **Step 1: Write the failing tests:**

```rust
fn lua() -> Value { json!({"kind":"lua_reservation"}) }
fn failover_at(ms: u32) -> Value { json!({"at_ms": ms, "target": "stock_store", "kind": {"kind": "failover"}}) }
fn with_faults(mut s: Value, f: Vec<Value>) -> Value { s["faults"] = json!(f); s }

#[test] fn lua_reservation_is_correct_and_beats_the_hot_row() {
    let kv = kv_run(kv_stock("valkey", lua(), None), scenario(400, 100, 200));
    let s = summary(&kv);
    assert!(s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s.checks);
    let sql = summary(&store_run(pg_box("db", json!({"kind":"select_for_update"}), "read_committed"), 400, 100, 200));
    assert!(s.latency.p99_ns < sql.latency.p99_ns);
    assert_eq!(s.skus[0].cache_value, Some(0));
}
#[test] fn a_slow_script_stalls_everyone() {
    let mut slow = kv_stock("valkey", lua(), None);
    slow["script_time"] = json!({"kind":"constant","ns":5_000_000});
    let p99 = |b| summary(&kv_run(b, scenario(400, 100, 200))).latency.p99_ns;
    assert!(p99(slow) > 10 * p99(kv_stock("valkey", lua(), None)));
}
#[test] fn memcached_decr_clamp_oversells_and_valkey_decr_does_not() {
    let mc = summary(&kv_run(kv_stock("memcached", json!({"kind":"kv_decr"}), None), scenario(200, 20, 200)));
    let vk = summary(&kv_run(kv_stock("valkey", json!({"kind":"kv_decr"}), None), scenario(200, 20, 200)));
    assert_eq!((mc.checks[0].status, vk.checks[0].status), (CheckStatus::Fail, CheckStatus::Pass));
}
#[test] fn failover_loses_acked_writes_and_oversells() {
    let r = kv_run(kv_stock("valkey", lua(), Some(100_000_000)), with_faults(scenario(2000, 500, 2000), vec![failover_at(500)]));
    assert!(counter(&r, r#"failover_lost_writes_total{box="kv"}"#) > 0);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Fail);
    assert!(gauge_last(&r, r#"stock_drift{sku="sku-0"}"#).unwrap() != 0.0);
}
#[test] fn failover_edge_cases() {
    let lost = |lag: u64, faults: Vec<Value>| {
        let r = kv_run(kv_stock("valkey", lua(), Some(lag)), with_faults(scenario(400, 100, 1000), faults));
        assert!(!r.summary.truncated);
        counter(&r, r#"failover_lost_writes_total{box="kv"}"#)
    };
    assert_eq!(lost(0, vec![failover_at(500)]), 0);           // zero lag: nothing unapplied
    assert_eq!(lost(100_000_000, vec![failover_at(0)]), 0);   // before any write
    assert_eq!(lost(100_000_000, vec![failover_at(120_000)]), 0); // after the run ends
    let twice = lost(100_000_000, vec![failover_at(300), failover_at(600)]);
    assert!(twice >= lost(100_000_000, vec![failover_at(300)]));
}
#[test] fn failed_order_writes_release_their_claims() {
    let mut d = design(vec![buyers(), checkout_box("checkout"), kv_stock("valkey", lua(), None),
        { let mut p = pg_box("db", json!({"kind":"conditional_update"}), "read_committed"); p["max_connections"] = json!(1); p }],
        &[("buyers","checkout","http"),("checkout","kv","stock_store"),("checkout","db","order_store")]);
    set(&mut d, "/boxes/1/pool_size", json!(4));
    let r = run(&request(d, scenario(200, 100, 100), "000000000000002a", 60_000));
    assert!(counter(&r, r#"errors_total{box="checkout",code="too_many_clients"}"#) > 0);
    let (kv, truth) = (r.engine.model().kv_view(0, 0).value, r.engine.model().stock_view(0).true_remaining);
    assert_eq!(kv, truth); // every compensation landed: no drift
}
#[test] fn sql_designs_register_no_drift_gauge() {
    let r = store_run(pg_box("db", json!({"kind":"conditional_update"}), "read_committed"), 50, 10, 100);
    assert!(r.buckets.iter().all(|b| !b.gauges.keys().any(|k| k.starts_with("stock_drift"))));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test kv`. Expected: FAIL (`"kv: cache_kv as a stock store is not modelled yet"`).
- [ ] **Step 3: Implement D13 and D21.**
  - The kv-stock attempt flow is: thread → reserve (kv) → connect on `db` → `ORDER_ONLY` txn → respond.
  - `Rejected(sold_out)` is decided on the reserve reply, with witness `[Reserved/Read (box kv), rejected]`.
  - A failed order txn (after `retry.max_attempts`) releases the claim (D3), sends `Incr` (retried without cap, ≥ 1 ms apart, like P2a's refused connect), and answers `error`.
  - `KvReplicate` applies writes in `write_seq` order at `max(t + lag, last_apply_ns)`.
  - Failover:
    1. lost writes = `write_seq − replica0.applied_seq`;
    2. copy replica 0's values into the primary;
    3. drop pending `KvReplicate` events by bumping a generation;
    4. re-base every replica on the new primary.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: fakepay provider state machine and the Go-compatible conformance run

**Files:**
- Create: `sims/flashsale/model/src/fakepay.rs` (`pub mod fakepay` in `lib.rs`)
- Test: `sims/flashsale/model/tests/fakepay.rs` (replays `testdata/conformance/fakepay.json`), plus unit tests in `fakepay.rs`

**Interfaces:**
- Consumes: `fnv1a64` (engine-core), `Dist`/`SampleNs`.
- Produces (`pub`, so the test crate and later tasks can use them):
  - **Request and reply types:**
    - `pub struct PayReq { pub order: u64, pub buyer: u32, pub amount: u64 }`
    - `pub enum PayStatus { Captured, Declined, Failed }` (Task 16 appends `Pending`, `Authorized`, `Voided`, `Refunded`)
    - `pub struct Reply { pub code: u16, pub status: Option<PayStatus>, pub error: Option<&'static str>, pub id: u32 }` (`id` is the 1-based creation index; "same body" means `Reply` equality)
    - `pub enum Start { New, Replay(Reply), Conflict, Reuse }` (409 `concurrent_request` / 400 `idempotency_key_reuse`)
    - `pub enum Completion { Reply(Reply), NoResponse }`
    - `pub struct Draws { pub u_error: f64, pub u_decline: f64, pub u_unknown: f64 }`
    - `pub struct Probs { pub error: f64, pub decline: f64, pub unknown: f64 }`
  - **`pub struct Provider`**, keyed by a `u32` key (the model's order id; the conformance harness maps strings with a `BTreeMap`):
    - `new()`, `reset()`
    - `start(key: u32, req: PayReq) -> Start`
    - `complete(key: u32, d: Draws, p: Probs) -> Completion`
    - `status(key) -> Option<PayStatus>`
    - `snapshot() -> (Vec<(u32, PayStatus)>, u32 /*inflight*/)`
  - **`pub struct GoPcg { hi: u64, lo: u64 }`:** `new(seed1, seed2)`, `next_u64()`, `go_float64()`. It is a bit-exact port of Go's `math/rand/v2` PCG.
  - `pub fn conformance_draws(seed: u64, key: &str, latency: &Dist) -> (u64, Draws)`, following D14's draw order.

- [ ] **Step 1: Get the reference values.** Write `${TMPDIR:-/tmp}/p2b-pcg/main.go` (outside the repo) and run `cd ${TMPDIR:-/tmp}/p2b-pcg && go mod init pcg >/dev/null 2>&1; go run .`:

```go
package main

import ("fmt"; "hash/fnv"; "math/rand/v2")

func main() {
	p := rand.NewPCG(1, 2)
	fmt.Println(p.Uint64(), p.Uint64(), p.Uint64())
	h := fnv.New64a(); h.Write([]byte("k1")); fmt.Println(h.Sum64())
	fmt.Println(rand.New(rand.NewPCG(1, 2)).Float64())
}
```

  Expected: three lines of numbers. Paste them, exactly as printed, into the unit test below in place of `A, B, C`, `K1` and `F`. Copy the PCG constants from `$(go env GOROOT)/src/math/rand/v2/pcg.go` (`mulHi`, `mulLo`, `incHi`, `incLo`, `cheapMul`).
- [ ] **Step 2: Write the failing tests:**

```rust
// fakepay.rs
#[test] fn go_pcg_is_bit_exact() {
    let mut p = GoPcg::new(1, 2);
    assert_eq!([p.next_u64(), p.next_u64(), p.next_u64()], [A, B, C]);
    assert_eq!(failcraft_engine_core::fnv1a64(b"k1"), K1);
    assert_eq!(GoPcg::new(1, 2).go_float64(), F);
}
#[test] fn replays_store_500s_and_reject_reuse() {
    let mut pv = Provider::new();
    let req = PayReq { order: 1, buyer: 0, amount: 100 };
    assert!(matches!(pv.start(7, req), Start::New));
    let first = pv.complete(7, Draws { u_error: 0.0, u_decline: 1.0, u_unknown: 1.0 }, Probs { error: 1.0, decline: 0.0, unknown: 0.0 });
    let Completion::Reply(r) = first else { panic!() };
    assert_eq!((r.code, r.status), (500, Some(PayStatus::Failed)));
    assert!(matches!(pv.start(7, req), Start::Replay(x) if x == r));
    assert!(matches!(pv.start(7, PayReq { amount: 200, ..req }), Start::Reuse));
}
```

```rust
// tests/fakepay.rs
#[test] fn fakepay_conformance_vectors_hold() {
    let root = testdata("conformance/fakepay.json");
    for case in root["cases"].as_array().unwrap() {
        replay_case(case); // ops: pay, pay_concurrent, config, reset, snapshot (P6a format)
    }
}
```

  - `replay_case`:
    - **Initial state:** a `Provider`, the case `config` (probabilities and latency), and `seed = u64::from_str_radix(case.seed, 16)`.
    - **`pay`:** `start`, then `complete` with `conformance_draws(seed, key, latency)`. Compare `expect.status` (`no_response` ↔ `Completion::NoResponse`), `payment_status`, `code` and `same_body_as` (equality with that step's `Reply`).
    - **`pay_concurrent`:** `count` starts, then completes the first. Compare the statuses as a multiset with `expect_statuses`.
    - **`config`:** merges fields. **`reset`:** resets with the new seed.
    - **`snapshot`:** compares `payments[{key,status}]` and `inflight`.
- [ ] **Step 3: Run** `cargo test --locked -p failcraft-sim-flashsale fakepay`. Expected: FAIL to compile (`GoPcg`, `Provider` undefined).
- [ ] **Step 4: Implement D14's provider and `GoPcg`.** `Uint64` is the 128-bit LCG step `state = state × mul + inc` (via `u128`), then DXSM: `hi ^= hi >> 32; hi *= cheapMul; hi ^= hi >> 48; hi *= lo | 1`.
- [ ] **Step 5: Verify.** Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS. All 7 fakepay cases hold, including `deterministic-per-key`'s pinned statuses.
- [ ] **Step 6:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report (the Go scratch file is outside the repo).

---

### Task 16: Full payment flows in the model (stored 500s, 429s, unknown outcome, auth/capture, pending, status checks, webhooks, late auth, refunds)

**Files:**
- Create: `src/payment.rs` (moves `start_payment`, `payment_done`, `payment_deadline`, `late_capture`, `capture` out of `model.rs`, rebuilt on `Provider`)
- Modify: `src/fakepay.rs` (statuses `Pending`, `Authorized`, `Voided`, `Refunded`; `refund`, `capture`, `void`), `src/model.rs` (`Event` 20–26, the `pending` outcome, system attempts for webhooks), `src/entities.rs` (`Order.refunds`; `Outcome::Pending`; `Attempt.system: bool`), `src/checks.rs` (`OrderFacts.refunds`, the D15 mismatch rule), `src/truth.rs`, `src/real.rs` (`refunds: 0`), `src/metrics.rs` (payment outcomes, `webhooks_total`, buyer `pending`)
- Test: `sims/flashsale/model/tests/payment_flows.rs`, and `tests/checks.rs` (+1 test)

**Interfaces:**
- Consumes: `Provider` (Task 15); `PaymentConfig` knobs and `payment_retry` (Task 1).
- Produces:
  - `pub(crate) enum Caller { Attempt(u32), Job(u32), System(u16) }`
  - `FlashSale::pay(ctx, caller: Caller, order: u32)`; the result comes back as `Effect::PayResult { caller, order, result: PayResult }`, with `PayResult { Captured, Authorized, Declined, Failed, Pending, Unknown }`
  - `FlashSale::refund(ctx, order)`
  - `FlashSale::webhook(ctx, payment, copy)`
  - **Checks:** `OrderFacts` gains `#[serde(default)] pub refunds: u32`. `evaluate` applies D15's mismatch rule.
  - `PaymentView` gains `refunded`, `pending`, `rate_limited`, `errors`, `unknown`, `webhooks`.
  - Test helper: `paid(pay: &[(&str, Value)], checkout: &[(&str, Value)], scen: Value) -> Run`. It is `with_pay(tiny(conditional_update, rc), 100 ms constant, fail 0, timeout 2000)`, with the patches set under `/boxes/3/<key>` (pay) and `/boxes/1/<key>` (checkout).

- [ ] **Step 1: Write the failing tests:**

```rust
fn retry(n: u32, backoff: Value) -> Value { json!({"max_attempts": n, "backoff": backoff}) }
fn pay_counter(r: &Run, outcome: &str) -> u64 { counter(r, &format!(r#"requests_total{{box="pay",outcome="{outcome}"}}"#)) }
fn pom(r: &Run) -> CheckStatus { summary(r).checks[4].status }

#[test] fn stored_500s_replay_until_retries_run_out() {
    let r = paid(&[("error_prob", json!(1.0))], &[("payment_retry", retry(3, json!({"kind":"fixed","ms":10})))], scenario(20, 10, 100));
    let orders = r.engine.model().stock_view(0).orders_created;
    assert_eq!(pay_counter(&r, "replay"), 2 * orders);
    assert_eq!(r.engine.model().stock_view(0).true_remaining, 10);
    assert_eq!(pom(&r), CheckStatus::Pass);
}
#[test] fn rate_limited_429s_are_retried_not_stored() {
    let r = paid(&[("rate_limit_per_s", json!(10))], &[("payment_retry", retry(5, json!({"kind":"full_jitter","base_ms":100,"cap_ms":1000})))], scenario(200, 200, 100));
    assert!(pay_counter(&r, "rate_limited") > 0 && r.engine.model().stock_view(0).confirmed > 10);
}
#[test] fn unknown_outcome_resolves_by_retrying_the_same_key() {
    let r = paid(&[("unknown_outcome_prob", json!(1.0))], &[("payment_retry", retry(2, json!({"kind":"none"})))], scenario(20, 10, 100));
    assert!(pay_counter(&r, "unknown") > 0);
    assert_eq!((r.engine.model().stock_view(0).confirmed, pom(&r)), (10, CheckStatus::Pass));
}
#[test] fn unknown_outcome_without_retry_leaves_a_capture_on_a_cancelled_order() {
    let r = paid(&[("unknown_outcome_prob", json!(1.0))], &[], scenario(20, 10, 100));
    let s = summary(&r);
    assert_eq!(s.checks[4].status, CheckStatus::Fail);
    let w = &s.checks[4].witnesses[0];
    assert_eq!((kind_name(&s.witness_events, w[0]), kind_name(&s.witness_events, w[1])), ("order_created", "payment_captured"));
}
#[test] fn pending_answers_pending_then_settles_by_webhook() {
    let r = paid(&[("pending", json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":1_000_000_000},"settle_fail_prob":0.0,
                   "status_check":{"first_after_ms":60000,"interval_ms":60000,"max_checks":1}})),
                  ("webhooks", json!({"kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                   "late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}}))], &[], scenario(20, 10, 100));
    assert_eq!(counter(&r, r#"requests_total{box="buyers",outcome="pending"}"#), 10);
    assert_eq!((r.engine.model().stock_view(0).confirmed, pom(&r)), (10, CheckStatus::Pass));
}
#[test] fn duplicate_out_of_order_webhooks_are_no_ops() {
    let r = paid(&[("pending", json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":1_000_000_000},"settle_fail_prob":0.5,
                   "status_check":{"first_after_ms":60000,"interval_ms":60000,"max_checks":1}})),
                  ("webhooks", json!({"kind":"on","delay":{"kind":"exponential","mean_ns":500_000_000},"duplicate_prob":1.0,
                   "late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}}))], &[], scenario(40, 20, 100));
    assert_eq!(pom(&r), CheckStatus::Pass);
    assert_eq!(counter(&r, r#"webhooks_total{box="pay"}"#), 2 * r.engine.model().stock_view(0).orders_created);
}
#[test] fn status_checks_settle_without_webhooks() {
    let r = paid(&[("pending", json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":2_000_000_000},"settle_fail_prob":0.0,
                   "status_check":{"first_after_ms":1000,"interval_ms":1000,"max_checks":3}}))], &[], scenario(20, 10, 100));
    assert_eq!(r.engine.model().stock_view(0).confirmed, 10);
}
#[test] fn late_authorization_is_refunded() {
    let r = paid(&[("fail_prob", json!(1.0)),
                  ("webhooks", json!({"kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                   "late_auth_prob":1.0,"late_auth_delay":{"kind":"constant","ns":1_000_000_000}}))], &[], scenario(20, 10, 100));
    assert_eq!(pay_counter(&r, "refunded"), r.engine.model().stock_view(0).orders_created);
    assert_eq!(pom(&r), CheckStatus::Pass);
}
#[test] fn delayed_capture_needs_no_refund_after_a_late_reply() {
    let late = [("latency", json!({"kind":"constant","ns":100_000_000})), ("timeout_ms", json!(50))];
    let mut delayed = late.to_vec();
    delayed.push(("capture", json!({"kind":"delayed","after_ms":500,"auto_void_ms":1000})));
    let d = paid(&delayed, &[], scenario(20, 10, 100));
    assert_eq!((pom(&d), pay_counter(&d, "refunded")), (CheckStatus::Pass, 0));
    assert_eq!(pom(&paid(&late, &[], scenario(20, 10, 100))), CheckStatus::Fail); // P2a late capture
}
```

  And in `tests/checks.rs`:

```rust
#[test] fn refunds_settle_captures_on_cancelled_orders() {
    // OrderFacts { status: Cancelled, captures: 1, refunds: 1 } → payment_order_match passes;
    // { Confirmed, captures: 2, refunds: 1 } → passes; { Confirmed, captures: 1, refunds: 1 } → fails
}
```

  Write that body as three `evaluate` calls over hand-built `CheckFacts`, asserting `checks[4].status`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test payment_flows --test checks`. Expected: FAIL (the knobs are ignored and `refunds` does not exist).
- [ ] **Step 3: Implement D15 on top of D14's provider.**
  - The model's draws come from `box/{id}/pay` in D14's order. A knob at its default draws nothing and schedules nothing (D1).
  - Keep P2a's `PaymentDone`/`PaymentDeadline`/`LateCapture` events and their trace kinds for the P2a path. New flows use events 20–26.
  - The system attempt for a webhook takes a thread and a connection like a buyer attempt. It never touches `Buyer.idem`, never calls `client_result`, and never counts as a client outcome.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands, plus `cargo test --locked -p failcraft-sim-flashsale --test real`. Expected: PASS. The P2a goldens are byte-identical (the P2a payment draws are unchanged), and the real-mode tests pass with `refunds: 0`.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 17: Queue core, the worker job pipeline, the direct async path, and RabbitMQ flow control

**Files:**
- Create: `src/queue/mod.rs`, `src/worker.rs`
- Modify: `src/model.rs` (direct path: stock decision → publish → respond `ok`; `Event::Published` 27, `Event::Deliver` 28, `Event::JobStep` 29), `src/sql/programs.rs` (purchase programs **without** `InsertOrder` for the direct path; worker `ORDER_ONLY` and `ORDER_ONLY_IDEMPOTENT`), `src/payment.rs` (`Caller::Job`), `src/metrics.rs` (queue gauges and counters for queue boxes; worker counters, `latency_ns{box=<worker>}`), `src/validate.rs` (`MODELLED` + `"queue_stream"`, `"worker"`; a temporary gate `"{id}: broker {b} is not modelled yet"` for `kafka`, `redis_streams`, `nats`, `sqs`, removed by Tasks 18–19)
- Test: `sims/flashsale/model/tests/queue.rs`

**Interfaces:**
- Consumes: `QueueTopo`, `WorkerTopo`, `CheckoutTopo.queue` (Task 3); `Caller`, `pay` (Task 16); the claims (Task 4).
- Produces:
  - **Messages:** `pub(crate) struct Msg { id: u32, kind: MsgKind, order: u32, claim_row: u32, sku: u16, buyer: u32, deliveries: u16, poison: bool, owner: u32 /*consumer or NONE*/ }` and `MsgKind { OrderRequested, OrderCreated }`.
  - **Queue:** `pub(crate) struct Queue { ready: VecDeque<u32>, msgs: Vec<Msg>, inflight: Vec<u32 /*per consumer*/>, blocked_publishers: VecDeque<u32> }`.
    - `FlashSale::publish(ctx, q, msg)`: the broker ack comes back as `Effect::PublishAck { producer, msg }`.
    - `FlashSale::deliver(ctx, q)`, `FlashSale::ack(ctx, q, msg)`, `FlashSale::nack(ctx, q, msg)`.
  - **Worker:** `pub(crate) struct Worker { slots: Servers /*replicas × concurrency*/, pools: Vec<Pool>, up: Vec<bool>, crash: Xoshiro256PlusPlus, poison: Xoshiro256PlusPlus, retry: Xoshiro256PlusPlus }`, and jobs in `Slab<Job { msg, worker, replica, step: u8, r#gen: u32, txn: u32 }>`.
  - `QueueView { ready: u32, inflight: u32, published: u64, redelivered: u64, dead: u64 }` via `FlashSale::queue_view(q) -> QueueView`.
  - Test helpers:
    - `rabbit(prefetch: u32, limit: u32, dlq: bool, alarm: u32) -> Value` (a broker JSON);
    - `async_design(broker: Value) -> Value`: `[buyers, checkout, db(pg conditional_update rc), q(queue_stream, publish constant 1 ms, deliver constant 1 ms), worker(replicas 2, concurrency 2, pool 2, process constant 5 ms, db_timeout 5000, retry {3, none}, idempotent true, crash 0, restart 5000, poison 0)]`, with links `buyers→checkout http`, `checkout→db stock_store`, `checkout→q queue_producer`, `worker→q queue_consumer`, `worker→db order_store`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn go(d: Value, s: Value, ms: u64) -> Run { run(&request(d, s, "000000000000002a", ms)) }
fn max_gauge(r: &Run, id: &str) -> f64 { r.buckets.iter().filter_map(|b| b.gauges.get(id)).fold(0.0, |a, &x| a.max(x)) }

#[test] fn direct_path_answers_ok_on_publish_and_the_worker_creates_orders() {
    let r = go(async_design(rabbit(10, 20, true, 100_000)), scenario(400, 100, 200), 60_000);
    let m = r.engine.model();
    assert_eq!((m.outcome_counts().ok, m.stock_view(0).confirmed), (100, 100));
    assert_eq!(counter(&r, r#"published_total{box="q"}"#), 100);
    assert_eq!(counter(&r, r#"requests_total{box="worker",outcome="ok"}"#), 100);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
}
#[test] fn buyers_hear_ok_before_their_order_exists() {
    let s = summary(&go(async_design(rabbit(10, 20, true, 100_000)), scenario(20, 20, 1000), 60_000));
    assert!(s.latency.p50_ns < 5_000_000); // under one process_time
}
#[test] fn slow_workers_build_depth_and_then_drain() {
    let mut d = async_design(rabbit(1, 20, true, 100_000));
    set(&mut d, "/boxes/4/replicas", json!(1)); set(&mut d, "/boxes/4/concurrency", json!(1));
    set(&mut d, "/boxes/4/process_time", json!({"kind":"constant","ns":50_000_000}));
    let r = go(d, scenario(400, 100, 200), 60_000);
    assert!(max_gauge(&r, r#"queue_depth{box="q"}"#) > 50.0);
    assert_eq!(gauge_last(&r, r#"queue_depth{box="q"}"#), Some(0.0));
}
#[test] fn prefetch_bounds_inflight() {
    let r = go(async_design(rabbit(3, 20, true, 100_000)), scenario(400, 100, 50), 60_000);
    assert!(max_gauge(&r, r#"inflight{box="q"}"#) <= 6.0);
}
#[test] fn memory_alarm_blocks_publishers() {
    let mut d = async_design(rabbit(1, 20, true, 10));
    set(&mut d, "/boxes/4/process_time", json!({"kind":"constant","ns":50_000_000}));
    let r = go(d, scenario(200, 100, 50), 60_000);
    assert!(max_gauge(&r, r#"queue_depth{box="q"}"#) <= 10.0);
    assert!(summary(&r).latency.p99_ns > 1_000_000_000);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test queue`. Expected: FAIL (`"q: queue_stream is not modelled yet"`).
- [ ] **Step 3: Implement D16 (RabbitMQ rows: prefetch and the memory alarm), D17 (direct) and D18 steps 1–4 (no crash or poison yet).**
  - A direct-path purchase claims at its commit with no order. The message carries the claim, and the worker's order txn converts it into an order.
  - A worker txn failure after `retry.max_attempts` nacks the message, so it is redelivered.
  - Every redelivery happens at least 1 ms after its nack (the D16 floor).
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 18: Redelivery: worker crash, poison and idempotency; RabbitMQ requeue and DLQ; NATS; SQS

**Files:**
- Modify: `src/queue/mod.rs` (leases for NATS/SQS, delivery limits, DLQ, `max_ack_pending`), `src/worker.rs` (crash points, restart, poison, the idempotent insert), `src/model.rs` (`Event::LeaseExpire` 30, `Event::WorkerRestart` 31), `src/metrics.rs` (`redeliveries_total`, `dead_letters_total`, `crashes_total`, worker outcomes `duplicate`/`poison`), `src/validate.rs` (drop `nats` and `sqs` from the broker gate)
- Test: `sims/flashsale/model/tests/worker.rs`

**Interfaces:**
- Consumes: `Queue`, `Worker`, `Job` (Task 17).
- Produces:
  - `FlashSale::worker_crash(ctx, w, replica)` and `FlashSale::worker_restart(ctx, w, replica)`.
  - `Msg.lease_gen: u32`.
  - Test helpers:
    - `nats(ack_wait_ms, max_deliver, max_ack_pending) -> Value`;
    - `sqs(vis_ms, max_receive, dlq) -> Value`;
    - `worker_patch(d: &mut Value, crash: f64, restart_ms: u32, poison: f64, idempotent: bool, process_ns: u64)`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn crash_after_commit_duplicates_only_without_idempotency() {
    let dup = |idempotent: bool| {
        let mut d = async_design(rabbit(10, 20, true, 100_000));
        worker_patch(&mut d, 0.3, 100, 0.0, idempotent, 5_000_000);
        summary(&go(d, scenario(400, 100, 200), 60_000)).checks[2].clone() // duplicate_orders
    };
    let off = dup(false);
    assert_eq!(off.status, CheckStatus::Fail);
    assert!(!off.witnesses.is_empty());
    assert_eq!(dup(true).status, CheckStatus::Pass);
}
#[test] fn poison_dead_letters_after_the_delivery_limit() {
    let mut d = async_design(rabbit(10, 5, true, 100_000));
    worker_patch(&mut d, 0.0, 100, 0.1, true, 5_000_000);
    let r = go(d, scenario(400, 100, 200), 60_000);
    let dead = counter(&r, r#"dead_letters_total{box="q"}"#);
    assert!(dead > 0 && counter(&r, r#"redeliveries_total{box="q"}"#) >= 4 * dead && !r.summary.truncated);
}
#[test] fn nats_ack_wait_redelivers_to_slow_live_workers() {
    let mut d = async_design(nats(10, 5, 1000));
    worker_patch(&mut d, 0.0, 100, 0.0, false, 50_000_000);
    let r = go(d, scenario(100, 100, 200), 60_000);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
    assert_eq!(summary(&r).checks[2].status, CheckStatus::Fail); // duplicates with no crash at all
}
#[test] fn nats_max_ack_pending_stalls_delivery() {
    let r = go(async_design(nats(30_000, 5, 2)), scenario(400, 100, 50), 60_000);
    assert!(max_gauge(&r, r#"inflight{box="q"}"#) <= 2.0);
}
#[test] fn sqs_visibility_timeout_feeds_the_dlq() {
    let mut d = async_design(sqs(10, 3, true));
    worker_patch(&mut d, 0.0, 100, 0.0, true, 50_000_000);
    assert!(counter(&go(d, scenario(100, 100, 200), 60_000), r#"dead_letters_total{box="q"}"#) > 0);
}
#[test] fn rabbitmq_requeues_a_crashed_workers_messages_at_once() {
    let mut d = async_design(rabbit(10, 20, true, 100_000));
    worker_patch(&mut d, 0.2, 1000, 0.0, true, 5_000_000);
    let r = go(d, scenario(400, 100, 200), 60_000);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 100);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test worker`. Expected: FAIL.
- [ ] **Step 3: Implement the redelivery rows of D16 (rabbitmq, nats, sqs) and D18's crash, restart, poison and idempotency.**
  - A crash cancels the replica's in-flight jobs. Their open txns abort, and their messages follow the broker's rule: requeue (rabbitmq), lease expiry (nats, sqs).
  - The replica's slots come back after `WorkerRestart`.
  - Under SQS and NATS, a lease expiring while the original job still runs redelivers the message. The original job's late ack is ignored (stale `lease_gen`).
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 19: Kafka (partitions, keys, offsets, rebalances, share groups) and Redis Streams (PEL, `XAUTOCLAIM`)

**Files:**
- Create: `src/queue/kafka.rs`, `src/queue/streams.rs`
- Modify: `src/queue/mod.rs` (dispatch per broker), `src/worker.rs` (group membership events), `src/model.rs` (`Event::RebalanceDone` 32, `Event::Autoclaim` 33), `src/metrics.rs` (`consumer_lag`, `rebalances_total`), `src/validate.rs` (delete the broker gate)
- Test: `sims/flashsale/model/tests/kafka.rs`

**Interfaces:**
- Consumes: `Queue`, `Msg`, the worker crash and restart hooks (Task 18).
- Produces:
  - `pub(crate) struct Partitions { logs: Vec<VecDeque<u32>>, committed: Vec<u64>, end: Vec<u64>, owner: Vec<u32 /*worker replica or NONE*/>, paused_until: Vec<u64>, r#gen: u32 }`
  - `pub(crate) struct Pel { pending: Vec<(u32 /*msg*/, u32 /*consumer*/, u64 /*delivered_ns*/)> }`
  - `fn partition_of(key: PartitionKey, sku_id: &str, order: u32, partitions: u32) -> u32`. `fnv1a64` over the SKU id is computed once in `init` and cached per SKU.
  - Test helpers: `kafka(partitions, key, rebalance, commit, consumer) -> Value` and `streams(idle_ms, interval_ms) -> Value`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn k(key: &str, rebalance: &str, commit: &str, consumer: &str) -> Value { kafka(6, key, rebalance, commit, consumer) }
fn wide_workers(d: &mut Value) { set(d, "/boxes/4/replicas", json!(3)); set(d, "/boxes/4/concurrency", json!(4)); }
fn last_ok_ns(r: &Run) -> u64 {
    r.buckets.iter().filter(|b| b.counters.contains_key(r#"requests_total{box="worker",outcome="ok"}"#)).map(|b| b.start_ns).max().unwrap()
}

#[test] fn sku_key_makes_one_hot_partition() {
    let lag = |key| { let mut d = async_design(k(key, "consumer", "after_process", "group")); wide_workers(&mut d);
        max_gauge(&go(d, scenario(2000, 2000, 200), 60_000), r#"consumer_lag{box="q"}"#) };
    assert!(lag("sku") > 5.0 * lag("order"));
}
#[test] fn classic_rebalance_stops_every_partition() {
    let drain = |rb| { let mut d = async_design(k("order", rb, "after_process", "group")); wide_workers(&mut d);
        worker_patch(&mut d, 0.05, 1000, 0.0, true, 5_000_000);
        let r = go(d, scenario(2000, 2000, 200), 60_000);
        assert!(counter(&r, r#"rebalances_total{box="q"}"#) > 0);
        last_ok_ns(&r) };
    assert!(drain("classic") > drain("consumer"));
}
#[test] fn committing_before_processing_loses_messages_on_crash() {
    let lost = |commit| { let mut d = async_design(k("order", "consumer", commit, "group"));
        worker_patch(&mut d, 0.1, 500, 0.0, true, 5_000_000);
        let r = go(d, scenario(400, 400, 200), 60_000);
        counter(&r, r#"published_total{box="q"}"#) - r.engine.model().stock_view(0).confirmed };
    assert!(lost("before_process") > 0);
    assert_eq!(lost("after_process"), 0);
}
#[test] fn poison_on_kafka_group_blocks_partition_until_duration() {
    let mut d = async_design(k("order", "consumer", "after_process", "group"));
    worker_patch(&mut d, 0.0, 100, 1.0, true, 1_000_000);
    let r = go(d, scenario(50, 50, 100), 10_000);
    assert!(!r.summary.truncated);
    assert!(gauge_last(&r, r#"consumer_lag{box="q"}"#).unwrap() > 0.0);
}
#[test] fn share_groups_dead_letter_after_five_deliveries() {
    let mut d = async_design(k("order", "consumer", "after_process", "share"));
    worker_patch(&mut d, 0.0, 100, 1.0, true, 1_000_000);
    let r = go(d, scenario(20, 20, 100), 60_000);
    let published = counter(&r, r#"published_total{box="q"}"#);
    assert_eq!(counter(&r, r#"dead_letters_total{box="q"}"#), published);
    assert_eq!(counter(&r, r#"redeliveries_total{box="q"}"#), 4 * published);
}
#[test] fn autoclaim_recovers_a_dead_consumers_pel() {
    let mut d = async_design(streams(100, 50));
    worker_patch(&mut d, 0.2, 30_000, 0.0, true, 5_000_000);
    let r = go(d, scenario(200, 200, 200), 60_000);
    assert_eq!(r.engine.model().stock_view(0).confirmed, counter(&r, r#"published_total{box="q"}"#));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test kafka`. Expected: FAIL (`"q: broker kafka is not modelled yet"`).
- [ ] **Step 3: Implement the kafka and redis_streams rows of D16.**
  - A crash or restart starts a rebalance: `classic` pauses every partition until `RebalanceDone`; `consumer` pauses only the partitions whose owner changes.
  - After a rebalance, a partition resumes at `committed`. With `after_process`, the processed-but-uncommitted messages are redelivered.
  - `consumer_lag` = Σ(`end − committed`), set on every publish and commit.
  - A share-group lock is 30 s and the delivery limit is 5 (fixed, Kafka 4.4 defaults).
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 20: Outbox relay (polling and CDC) and the outbox order path

**Files:**
- Create: `src/outbox.rs`
- Modify: `src/sql/programs.rs` (an `InsertOutbox` step after `InsertOrder` when the order store has a relay), `src/worker.rs` (`OrderCreated` jobs: pay, confirm or cancel+restore, no insert; a repeat delivery whose payment already settled counts as `duplicate`), `src/model.rs` (`Event::RelayTick` 34, `Event::RelayRestart` 35), `src/metrics.rs` (`outbox_pending`, `wal_retained_rows`, relay `published_total`), `src/validate.rs` (`MODELLED` + `"outbox_relay"`)
- Test: `sims/flashsale/model/tests/outbox.rs`

**Interfaces:**
- Consumes: `publish` (Task 17); worker jobs (Tasks 17–18); `pay` (Task 16).
- Produces:
  - `pub(crate) struct Relay { unsent: VecDeque<u32 /*order*/>, sending: Vec<u32>, up: bool, r#gen: u32, crash: Xoshiro256PlusPlus, lag: Xoshiro256PlusPlus }`
  - `FlashSale::relay_tick(ctx, relay)`
  - `RelayView { unsent: u32, published: u64, republished: u64 }` via `FlashSale::relay_view(r) -> RelayView`
  - Test helper `outbox_design(mode: Value, crash_prob: f64) -> Value`:
    - boxes `[buyers, checkout, db(pg conditional_update rc), relay, q(rabbit(10, 20, true, 100000)), worker(as in async_design), pay(latency constant 100 ms, fail 0.1, timeout 2000)]`;
    - links `buyers→checkout http`, `checkout→db stock_store`, `relay→db outbox_source`, `relay→q queue_producer`, `worker→q queue_consumer`, `worker→db order_store`, `worker→pay payment_provider`, `worker→db stock_store`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn polling(ms: u32) -> Value { json!({"kind":"polling","interval_ms":ms,"batch":100}) }
fn commits(r: &Run) -> u64 { counter(r, r#"requests_total{box="db",outcome="commit"}"#) }

#[test] fn polling_relay_publishes_every_order_once() {
    let r = go(outbox_design(polling(100), 0.0), scenario(400, 100, 200), 60_000);
    let created = r.engine.model().stock_view(0).orders_created;
    assert_eq!(counter(&r, r#"published_total{box="relay"}"#), created);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
    assert_eq!(gauge_last(&r, r#"outbox_pending{box="relay"}"#), Some(0.0));
}
#[test] fn poll_interval_trades_db_load_for_latency() {
    let fast = go(outbox_design(polling(10), 0.0), scenario(400, 100, 200), 60_000);
    let slow = go(outbox_design(polling(1000), 0.0), scenario(400, 100, 200), 60_000);
    assert!(commits(&fast) > commits(&slow));
}
#[test] fn relay_crash_republishes_and_idempotent_workers_absorb_it() {
    let r = go(outbox_design(polling(100), 0.5), scenario(400, 100, 200), 60_000);
    assert!(counter(&r, r#"requests_total{box="worker",outcome="duplicate"}"#) > 0);
    let s = summary(&r);
    assert_eq!((s.checks[2].status, s.checks[4].status), (CheckStatus::Pass, CheckStatus::Pass));
}
#[test] fn cdc_publishes_after_lag_without_polling_load() {
    let cdc = go(outbox_design(json!({"kind":"cdc","lag":{"kind":"constant","ns":50_000_000}}), 0.0), scenario(400, 100, 200), 60_000);
    let poll = go(outbox_design(polling(10), 0.0), scenario(400, 100, 200), 60_000);
    assert!(commits(&cdc) < commits(&poll));
    assert!(max_gauge(&cdc, r#"wal_retained_rows{box="relay"}"#) > 0.0);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test outbox`. Expected: FAIL.
- [ ] **Step 3: Implement D17 (the outbox path) and D19.**
  - A relay tick that finds nothing still costs its one statement.
  - A crashed relay schedules `RelayRestart` and stops ticking. On restart it republishes `sending` before polling again.
  - The worker's payment for an `OrderCreated` uses the order's key, so a republished message replays the stored provider reply and never charges twice.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 21: Reservation TTL and the expiry job

**Files:**
- Create: `src/expiry.rs`; `testdata/flashsale/scenarios/reservation-ttl-demo.json` (biome-formatted): `skus [{id "sku-0", stock 50, per_user_limit 1}]`, `buyers {count 200, uniform{window_ms 10000}, dc 0, dc_delay constant 0, think constant 0, retry {1, none}, timeout_ms 30000}`, `payment_window_ms 3000`
- Modify: `src/entities.rs` (`Order.expires_ns`), `src/sql/programs.rs` (`CONFIRM_GUARDED`; `EXPIRE` = `SelectExpired, CancelAndRestore, Commit`), `src/payment.rs` (with expiry, a timeout, unknown or pending payment leaves the order pending; a capture on an expired order → refund), `src/model.rs` (`Event::ExpiryTick` 36), `src/metrics.rs` (`expired_total`), `src/validate.rs` (`MODELLED` + `"reservation_expiry"`)
- Test: `sims/flashsale/model/tests/expiry.rs`

**Interfaces:**
- Consumes: `ExpiryTopo` (Task 3); the restore paths (SQL in P2a, kv `Incr` from Task 14); `refund` (Task 16).
- Produces:
  - `FlashSale::expiry_tick(ctx)`: a system txn on the expiry box's own connection (one gate slot, opened lazily).
  - `PaymentView.expired_refunds`.
  - Test helper `ttl_design(with_expiry: bool) -> Value`: `with_pay(tiny(conditional_update, rc), latency 5 s constant, fail 0, timeout 10_000)`, plus box `expiry {interval_ms 1000, batch 100}` and links `expiry→pg order_store`, `expiry→pg stock_store` when `with_expiry`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn expiry_releases_unpaid_holds_and_refunds_late_captures() {
    let r = go(ttl_design(true), scenario_file("reservation-ttl-demo"), 60_000);
    let expired = counter(&r, r#"expired_total{box="expiry"}"#);
    assert!(expired > 0);
    assert_eq!(pay_counter(&r, "refunded"), expired);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
}
#[test] fn without_expiry_the_p2a_window_applies() {
    let r = go(ttl_design(false), scenario_file("reservation-ttl-demo"), 60_000);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Fail); // P2a D4 late capture
}
#[test] fn expired_units_are_sold_again() {
    let r = go(ttl_design(true), scenario_file("reservation-ttl-demo"), 60_000);
    assert!(r.engine.model().stock_view(0).orders_created > 50);
}
#[test] fn the_batch_bounds_each_tick() {
    let mut d = ttl_design(true);
    set(&mut d, "/boxes/4/batch", json!(1));
    assert!(counter(&go(d, scenario_file("reservation-ttl-demo"), 60_000), r#"expired_total{box="expiry"}"#) <= 60);
}
```

  Move `pay_counter` from Task 16's test file into `tests/common`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test expiry`. Expected: FAIL.
- [ ] **Step 3: Implement D20.**
  - The first tick fires at `interval_ms`, then every `interval_ms` until the run end.
  - A tick whose previous txn is still running skips (no overlap).
  - For `row_per_unit` designs, `CancelAndRestore` frees the order's unit row. For kv stock, it sends `Incr` after its commit.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical.
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`; biome-format the scenario file. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 22: Reconciler, and removing the `MODELLED` gate

**Files:**
- Create: `src/reconciler.rs`; `testdata/flashsale/scenarios/redis-failover.json` (biome-formatted): `alibaba-2012-mini` plus `faults: [{at_ms: 500, target: "stock_store", kind: {kind: "failover"}}]`
- Modify: `src/model.rs` (`Event::ReconcileTick` 37), `src/metrics.rs` (`reconciled_total{box,kind}`), `src/validate.rs` and `src/lib.rs` (**delete** `MODELLED` and the gate), `tests/validate.rs` (replace `unmodelled_kinds_are_gated_by_name` with `every_p2b_preset_builds`)
- Test: `sims/flashsale/model/tests/reconciler.rs`

**Interfaces:**
- Consumes: `SetStock` (Task 14), `refund`/`pay` status queries (Task 16), order-store txns (Task 4).
- Produces:
  - `FlashSale::reconcile_tick(ctx, r)`.
  - **repair_stock:** one statement counting live orders per SKU, then `SetStock { value: initial − live }`, emitting `Reconciled`.
  - **repair_payments:** one statement listing pending orders older than `settle_after_ms` and cancelled orders with net captures > 0. Per order, in id order: a provider status query (the `start` replay path with the order key), then confirm, cancel+restore, or refund.

- [ ] **Step 1: Write the failing tests:**

```rust
fn p08(patches: &[(&str, Value)]) -> Value { let mut d = preset("08-redis-queue"); for (p, v) in patches { set(&mut d, p, v.clone()); } d }
fn lag100() -> (&'static str, Value) { ("/boxes/3/replication/lag", json!({"kind":"exponential","mean_ns":100_000_000})) }

#[test] fn every_p2b_preset_builds() {
    for p in ["05-group-commit", "06-row-per-unit", "07-bucketed", "08-redis-queue"] {
        try_build(&request(preset(p), scenario_file("alibaba-2012-mini"), "000000000000002a", 1000)).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}
#[test] fn reconciling_often_shrinks_failover_oversell() {
    let over = |patches: &[(&str, Value)]| summary(&go(p08(patches), scenario_file("redis-failover"), 60_000)).checks[0].value;
    let none = over(&[lag100(), ("/boxes/9/repair_stock", json!(false))]);
    let often = over(&[lag100(), ("/boxes/9/interval_ms", json!(200))]);
    assert!(often < none, "{often} vs {none}");
}
#[test] fn reconciling_faster_than_the_drift_window_oversells_without_faults() {
    let s = summary(&go(p08(&[("/boxes/9/interval_ms", json!(10))]), scenario_file("alibaba-2012-mini"), 60_000));
    assert_eq!(s.checks[0].status, CheckStatus::Fail); // in-flight claims are invisible to the reconciler
    let off = summary(&go(p08(&[("/boxes/9/repair_stock", json!(false))]), scenario_file("alibaba-2012-mini"), 60_000));
    assert_eq!(off.checks[0].status, CheckStatus::Pass);
}
#[test] fn payment_repair_refunds_captures_on_cancelled_orders() {
    // Without the expiry box, an unknown outcome ends in restore + cancel (P2a D4), leaving a capture on a
    // cancelled order; with it, the order would stay pending and go unjudged.
    let go_p08 = |repair: bool| { let mut d = p08(&[("/boxes/8/unknown_outcome_prob", json!(1.0)),
        ("/boxes/9/repair_payments", json!(repair))]); drop_box(&mut d, "expiry");
        summary(&go(d, scenario_file("alibaba-2012-mini"), 60_000)).checks[4].status };
    assert_eq!((go_p08(true), go_p08(false)), (CheckStatus::Pass, CheckStatus::Fail));
}
#[test] fn periodic_jobs_stop_at_duration() {
    let r = go(preset("08-redis-queue"), scenario_file("alibaba-2012-mini"), 5_000);
    assert!(!r.summary.truncated && r.summary.end_time_ns <= 5_000_000_000);
}
```

  `drop_box(d, id)` (new in `tests/common`) removes the box and every link that touches it.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test reconciler`. Expected: FAIL (`"recon: reconciler is not modelled yet"`).
- [ ] **Step 3: Implement D20 (the reconciler half of D15 and D13's repair).** Then delete the gate. Ticks follow Task 21's rule: the first at `interval_ms`, never overlapping.
- [ ] **Step 4: Verify** with the Task 5 Step 4 commands. Expected: PASS, with the goldens byte-identical and no `is not modelled yet` text left in `src/` (`grep -rn "not modelled yet" sims/flashsale/model/src` prints nothing).
- [ ] **Step 5:** `cargo fmt -p failcraft-sim-flashsale`; biome-format the scenario file. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---
### Task 23: Presets 05–08 proven: qualitative tests, conformance vectors, goldens, wasm and browser replay

**Files:**
- Create:
  - `sims/flashsale/model/tests/presets_p2b.rs`
  - `testdata/conformance/flashsale-stores-async.json` (format A8; biome-formatted)
  - `testdata/goldens/flashsale-stores-async.json` (written by the skeleton test and `make goldens`)
- Modify: `sims/flashsale/model/tests/conformance.rs` (replay both conformance files), `packages/engine-wasm/test/determinism.test.ts` (+1 test)
- Do not touch: `testdata/conformance/flashsale.json` (P6a replays it on real infra)

**Interfaces:**
- Consumes: every engine task; the preset files and `box-defaults.json` (Task 3); the scenario files (Tasks 21, 22).
- Produces:
  - **Golden cases** (seed `000000000000002a`, 60 s, `bucket_ms` 100), in this order:

| Name | Preset | Scenario | Patches |
|---|---|---|---|
| `preset-05-group-commit-seed42` | 05 | `alibaba-2012-mini` | — |
| `preset-06-row-per-unit-seed42` | 06 | same | — |
| `preset-07-bucketed-seed42` | 07 | same | — |
| `preset-08-redis-queue-seed42` | 08 | same | — |
| `preset-08-redis-failover-seed42` | 08 | `redis-failover` | `/boxes/3/replication/lag` = exponential{100 ms} |
| `preset-08-rabbitmq-seed42` | 08 | `alibaba-2012-mini` | `/boxes/6/broker` = `{kind:"rabbitmq", prefetch:10, delivery_limit:20, dead_letter:true, memory_alarm_msgs:100000}` |
| `preset-01-mysql-rr-seed42` | 01 | same | `/boxes/3` = box-defaults `mysql`, id `pg`, strategy `naive_rmw` |
| `preset-04-yugabyte-seed42` | 04 | same | `/boxes/3` = box-defaults `distributed_sql`, id `pg` |
| `preset-04-dynamodb-seed42` | 04 | same | `/boxes/3` = box-defaults `nosql`, id `pg` |

  - **Conformance cases** (top level: `version 1`, seed `000000000000002a`, `duration_ms` 60000, scenario `flashsale/scenarios/alibaba-2012-mini.json`). "Five pass" means `oversold`, `undersold`, `duplicate_orders`, `per_user_limit` and `payment_order_match` are all `pass`.

| Case | Preset, scenario, patch | Expect |
|---|---|---|
| `p05-group-commit` | 05 | `oversold` pass, `undersold` pass |
| `p06-row-per-unit` | 06 | five pass |
| `p07-one-probe` | 07 | `oversold` pass, `undersold` fail |
| `p07-all-probes` | 07, `/boxes/3/strategy/probes` 8 | `undersold` pass |
| `p08-redis-queue` | 08 | five pass; `counters_gt0` `published_total{box="relay"}`, `published_total{box="orders"}` |
| `p08-redis-failover` | 08, scenario `flashsale/scenarios/redis-failover.json`, lag patch | `oversold` fail; `counters_gt0` `failover_lost_writes_total{box="kv"}` |
| `p08-rabbitmq`, `p08-nats`, `p08-redis-streams`, `p08-sqs` | 08, `/boxes/6/broker` = `{kind:"rabbitmq", prefetch:10, delivery_limit:20, dead_letter:true, memory_alarm_msgs:100000}` / `{kind:"nats", ack_wait_ms:30000, max_deliver:5, max_ack_pending:1000}` / `{kind:"redis_streams", autoclaim_idle_ms:30000, autoclaim_interval_ms:5000}` / `{kind:"sqs", visibility_timeout_ms:30000, max_receive_count:5, dead_letter:true}` | five pass |
| `p01-mysql-rr` | 01, `/boxes/3` mysql naive RR | `oversold` fail, `lost_update_witnesses` true |
| `p01-mysql-serializable` | the same, with isolation `serializable` | `oversold` pass; `counters_gt0` `errors_total{box="checkout",code="deadlock"}` |
| `p04-mysql` | 04, `/boxes/3` mysql conditional | `oversold` pass, `undersold` pass |
| `p04-yugabyte` | 04, `/boxes/3` box-defaults distributed_sql | `oversold` pass |
| `p04-tidb` | 04, `/boxes/3` distributed_sql with flavor `{kind:"tidb", tso_time: exponential{500 µs}}` | `oversold` pass |
| `p04-dynamodb` | 04, `/boxes/3` box-defaults nosql | `oversold` pass |

- [ ] **Step 1: Write the failing tests.** In `tests/presets_p2b.rs` (`go(preset, scenario, patches) -> (Run, FlashSaleSummary)` as in P2a's `presets.rs`):

```rust
#[test] fn p05_group_commit_is_correct_and_faster_than_p02() {
    let (_, s5) = go("05-group-commit", "alibaba-2012-mini", &[]);
    let (_, s2) = go("02-select-for-update", "alibaba-2012-mini", &[]);
    assert_eq!(s5.checks[0].status, CheckStatus::Pass);
    assert!(s5.latency.p99_ns < s2.latency.p99_ns);
}
#[test] fn p06_row_per_unit_passes_every_check_without_a_hot_lock() {
    let (r6, s6) = go("06-row-per-unit", "alibaba-2012-mini", &[]);
    let (r2, _) = go("02-select-for-update", "alibaba-2012-mini", &[]);
    assert!(s6.checks.iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s6.checks);
    let w = |r: &Run| counter(r, r#"lock_waits_total{box="pg"}"#);
    assert!(w(&r6) * 10 < w(&r2));
}
#[test] fn p07_bucketed_false_sold_out_and_its_fix() {
    let (_, s) = go("07-bucketed", "alibaba-2012-mini", &[]);
    assert_eq!((s.checks[0].status, s.checks[1].status), (CheckStatus::Pass, CheckStatus::Fail));
    let (_, fixed) = go("07-bucketed", "alibaba-2012-mini", &[("/boxes/3/strategy/probes", json!(8))]);
    assert_eq!(fixed.checks[1].status, CheckStatus::Pass);
}
#[test] fn p08_redis_queue_passes_every_check_and_answers_fastest() {
    let (_, s8) = go("08-redis-queue", "alibaba-2012-mini", &[]);
    let (_, s4) = go("04-conditional-update", "alibaba-2012-mini", &[]);
    assert!(s8.checks[..5].iter().all(|c| c.status == CheckStatus::Pass), "{:?}", s8.checks);
    assert!(s8.latency.p99_ns < s4.latency.p99_ns);
}
#[test] fn p08_failover_oversells() {
    let (r, s) = go("08-redis-queue", "redis-failover", &[("/boxes/3/replication/lag", json!({"kind":"exponential","mean_ns":100_000_000}))]);
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    assert!(counter(&r, r#"failover_lost_writes_total{box="kv"}"#) > 0);
}
#[test] fn cut_off_async_run_judges_only_settled_state() {
    let r = run(&request(preset("08-redis-queue"), scenario_file("alibaba-2012-mini"), "000000000000002a", 1_500));
    let s = summary(&r);
    for i in [0, 2, 4] { assert_eq!(s.checks[i].status, CheckStatus::Pass, "{:?}", s.checks[i]); }
    assert!(r.engine.model().queue_view(0).ready + r.engine.model().relay_view(0).unsent > 0); // work was in flight
}
#[test] fn golden_requests_match_preset_files() { /* each case's params == composed preset + scenario + patches (table above) */ }
#[test] #[ignore] fn write_p2b_golden_skeleton() { /* writes the 9 cases with `name` and `request` only, pretty + trailing newline */ }
```

  Write the bodies of the last two from the golden-case table. They share a `golden_cases() -> Vec<(&str, RunRequest)>` builder.

  In `packages/engine-wasm/test/determinism.test.ts`:

```ts
test("invalid p2b design throws and the instance stays usable", () => {
  const p08 = goldens.find((c) => c.name === "preset-08-redis-queue-seed42");
  if (!p08) throw new Error("no preset 08 golden case");
  const bad = structuredClone(p08.request) as { params: { design: { boxes: Record<string, Record<string, unknown>>[] } } };
  bad.params.design.boxes[6].broker.partitions = 0;
  expect(() => new Runner(JSON.stringify(bad))).toThrow(/orders: broker.partitions must be > 0/);
  expect(run(p08.request).result_hash).toBe(p08.result_hash);
});
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test presets_p2b --test conformance`. Expected: FAIL. `golden_requests_match_preset_files` cannot find `flashsale-stores-async.json`, and the new conformance file is missing.
- [ ] **Step 3: Write the conformance file and the goldens.**
  1. Write `testdata/conformance/flashsale-stores-async.json` from the table and biome-format it.
  2. Make `conformance_vectors_hold` loop over `["conformance/flashsale.json", "conformance/flashsale-stores-async.json"]`.
  3. Run `cargo test --locked -p failcraft-sim-flashsale --test presets_p2b -- --ignored write_p2b_golden_skeleton`, then `PATH=/opt/homebrew/bin:$PATH make goldens`.
  4. Check that `make goldens` rewrote nothing else: `git diff --stat -- testdata/goldens/flashsale-presets.json testdata/goldens/toy-dists.json testdata/goldens/toy-single-queue.json` must print nothing (D1; read-only git).
  5. Check that a second run reproduces the new file: `cp testdata/goldens/flashsale-stores-async.json "${TMPDIR:-/tmp}/p2b-goldens.first.json" && PATH=/opt/homebrew/bin:$PATH make goldens && cmp testdata/goldens/flashsale-stores-async.json "${TMPDIR:-/tmp}/p2b-goldens.first.json"`. Expected: no output.
  6. Biome-format the golden file.
- [ ] **Step 4: Verify.**
  - Run `cargo clippy --locked --workspace --all-targets -- -D warnings` (strict from here on). Expected: no warnings.
  - Run `PATH=/opt/homebrew/bin:$PATH make test`, then `PATH=/opt/homebrew/bin:$PATH make e2e`. Expected:
    - every Rust, wasm and client golden test passes for all three flashsale/toy files plus the new one;
    - Playwright replays every golden through `/lab/run/` on chromium, firefox and webkit with identical `result-hash` and `output-hash`;
    - `gzip -c packages/engine-wasm/pkg/*.wasm | wc -c` is < 1,500,000.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 24: `@failcraft/sim-flashsale-ui`: the new kinds in catalogue, hints, capabilities, roles, validation, presets, node lines and event views

**Files:**
- Modify: `sims/flashsale/ui/src/{catalogue,hints,capabilities,roles,validate,presets,metrics,results}.ts`
- Modify (tests): `sims/flashsale/ui/test/{catalogue,roles,validate,presets,contract,hints}.test.ts`, `sims/flashsale/ui/test/validation-vectors.json`

**Interfaces:**
- Consumes: the Task 2 types; the preset files, `box-defaults.json` and scenario files; the Task 23 engine (wasm) for the contract and conformance tests.
- Produces:
  - **`CATALOGUE` adds:**

| Kind | Label | Icon | Category | Single |
|---|---|---|---|---|
| `mysql` | "MySQL" | "M" | Data | no |
| `distributed_sql` | "Distributed SQL" | "D" | Data | no |
| `nosql` | "NoSQL" | "N" | Data | no |
| `connection_pooler` | "Connection pooler" | "≡" | Data | no |
| `cache_kv` | "Cache / KV" | "K" | Data | no |
| `queue_stream` | "Stream / queue" | "Q" | Data | no |
| `worker` | "Worker" | "W" | Services | no |
| `outbox_relay` | "Outbox relay" | "O" | Services | no |
| `reconciler` | "Reconciler" | "R" | Services | no |
| `reservation_expiry` | "Reservation expiry" | "T" | Services | **yes** |

  - **`capabilities.ts`:** `CAPABILITY_ROWS` mirrors `capabilities.rs` (kind, flavor, strategies, isolations). Add `supportedStrategiesFor(box: BoxSpec): string[]` and `supportedIsolationsFor(box: BoxSpec): string[]` (flavor row first). The old `supportedStrategies(kind)` and `supportedIsolations(kind)` stay, returning the kind's widest row. `STRATEGY_LABEL` adds:
    - `group_commit`: "Group commit (coalescing writer)"
    - `row_per_unit`: "Row per unit + SKIP LOCKED"
    - `bucketed`: "Bucketed stock"
    - `lua_reservation`: "Lua reservation"
    - `kv_decr`: "DECR"
    - `redis_lock`: "Redis lock (SET NX PX)"
    - `advisory_lock`: "Advisory lock"
  - **`hints.ts`:** a `BOX_HINTS` entry for every new kind; the checkout's and payment's new fields; strategy help strings; `variantDefaults`:
    - strategies: `group_commit {max_batch:32, max_wait_us:500}`, `row_per_unit {on_empty:"wait_locked"}`, `bucketed {buckets:8, probes:1}`, `redis_lock {ttl_ms:1000, fencing:false}`, `advisory_lock {scope:"transaction"}`
    - brokers: `kafka` = preset 08's; `rabbitmq {prefetch:10, delivery_limit:20, dead_letter:true, memory_alarm_msgs:100000}`; `nats {ack_wait_ms:30000, max_deliver:5, max_ack_pending:1000}`; `redis_streams {autoclaim_idle_ms:30000, autoclaim_interval_ms:5000}`; `sqs {visibility_timeout_ms:30000, max_receive_count:5, dead_letter:true}`
    - `replication`: `async {replicas:1, lag:{kind:"exponential", mean_ns:1000000}}`
    - outbox `mode`: `polling {interval_ms:100, batch:100}`, `cdc {lag:{kind:"exponential", mean_ns:50000000}}`
    - payment: `pending.on` and `webhooks.on` take the values used in Task 16's tests
    - `gc_pause.pauses`: `{prob:0.01, duration:{kind:"constant", ns:300000000}}`
  - **`roles.ts`:**
    - `ROLE_TABLE` mirrors Task 3's table, with `ROLE_LABEL` for the 6 new roles.
    - `rolesFor(from: BoxKind, to: BoxKind): Role[]` lists the candidates in table order.
    - `canConnect(d, from, to, role?: Role)`: without `role`, it tries the candidates in order and returns the first that passes the single-link rules. With `role`, it checks only that one. New single-link reasons: `"{from} already has an order store ({to})."`, `"{from} already has a queue ({to})."`, `"{from} already has a lock backend ({to})."`, `"{from} already has an upstream ({to})."`.
    - `inferRole(from, to)` keeps its signature (the first candidate).
  - **`validate.ts`:** mirrors Task 3's graph rules 1–11 (the same messages, in sentence form, starting `"{box}: "`). Value rules and faults stay engine-only (P3a-8).
  - **`presets.ts`:**
    - `PRESETS` adds 05–08: ids from D25; names `group-commit`, `row-per-unit`, `bucketed`, `redis-queue`; one-sentence stories.
    - `boxDefaults(kind)` searches the presets in order, then `box-defaults.json`.
    - `SCENARIOS` adds `redis-failover` and `reservation-ttl-demo`.
  - **`metrics.ts`:**
    - `nodeLines` gets a case per new kind (two lines at most; live gauges where D23 defines them, e.g. a queue's `queue_depth` and `consumer_lag`, a kv's `queue_depth`, a pooler's `server_connections/pool_size`).
    - `metricIdsFor` adds the D23 gauges for the boxes present.
  - **`results.ts`:** `eventView` gets a case per new `DomainEventKind` variant, e.g. `reserved` → `{op:"RESERVE", sku, detail:"stock → value"}` and `failover` → `{op:"FAILOVER", detail:"lost N acked writes"}`.

- [ ] **Step 1: Write the failing tests:**

```ts
// catalogue.test.ts
test("p2b catalogue entries", () => {
  expect(CATALOGUE.cache_kv).toEqual({ label: "Cache / KV", icon: "K", category: "Data", single: false });
  expect(CATALOGUE.reservation_expiry.single).toBe(true);
});
// roles.test.ts (replaces "each (from, to) kind pair has at most one role")
test("role candidates per kind pair follow ROLE_TABLE order", () => {
  expect(rolesFor("checkout", "postgres")).toEqual(["stock_store", "order_store"]);
  expect(rolesFor("checkout", "cache_kv")).toEqual(["stock_store", "lock_backend"]);
  expect(rolesFor("worker", "queue_stream")).toEqual(["queue_consumer"]);
  expect(inferRole("checkout", "payment")).toBe("payment_provider");
});
test("canConnect picks the next free role", () => {
  const d = structuredClone(PRESETS.find((p) => p.id === "08-redis-queue")!.design);
  d.links = d.links.filter((l) => !(l.from === "checkout" && l.to === "pg"));
  expect(canConnect(d, "checkout", "pg")).toEqual({ ok: true, role: "order_store" });
  expect(canConnect(d, "checkout", "pg", "stock_store")).toEqual({ ok: false, reason: "checkout already has a stock store (kv)." });
});
// capabilities (in roles.test.ts beside the existing "capabilities" test)
test("capabilities follow the flavor", () => {
  const mc = { ...PRESETS[7].design.boxes[3], flavor: "memcached" } as BoxSpec;
  expect(supportedStrategiesFor(mc)).toEqual(["kv_decr"]);
  expect(supportedIsolationsFor({ ...(boxDefaults("distributed_sql") as object), id: "d", kind: "distributed_sql",
    flavor: { kind: "tidb", tso_time: { kind: "constant", ns: 1 } } } as BoxSpec)).not.toContain("serializable");
});
// presets.test.ts
test("eight presets, defaults for every kind", () => {
  expect(PRESETS.map((p) => p.id)).toEqual(["01-naive-rmw", "02-select-for-update", "03-optimistic-retry",
    "04-conditional-update", "05-group-commit", "06-row-per-unit", "07-bucketed", "08-redis-queue"]);
  for (const k of boxKinds()) expect(Object.keys(boxDefaults(k)).length > 0 || k === "buyers", k).toBe(true);
});
// hints.test.ts
test("every strategy option has a label and help", () => {
  const opts = BOX_HINTS.postgres.strategy.options ?? {};
  for (const s of Object.keys(STRATEGY_LABEL)) expect(opts[s]?.help, s).toBeTruthy();
});
// contract.test.ts
test("preset 08 output matches every selector", () => { /* as the preset 01 test, over presetRequest("08-redis-queue") */ });
```

  Extend `validation-vectors.json` with the 12 Task 3 `rejects_invalid_p2b_designs` cases that are graph or capability rules (each with `ok: false` and its message substring), plus `p2b-sample` (preset 08, `ok: true`). Change the count assertion in `validate.test.ts` from 13 to 26. The existing wasm `conformance.test.ts` then checks that the engine agrees with every vector.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck`. Expected: FAIL. `CATALOGUE` and `BOX_HINTS` miss the new kinds, and `nodeLines`/`eventView` are not exhaustive.
- [ ] **Step 3: Implement the Interfaces above.** Import `box-defaults.json` and the new preset and scenario JSON files with relative paths, as `presets.ts` does for 01–04.
- [ ] **Step 4: Verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck`. Expected: all exit 0. `apps/web` still typechecks, because every changed signature stays compatible.
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 25: Workspace: a link-role picker, capability by flavor, presets 05–08 available, e2e

**Files:**
- Modify:
  - `apps/web/components/workspace/inspector/connections.tsx` (one target option per (box, role) candidate)
  - `apps/web/components/workspace/inspector/inspector.tsx` (`filterOptions` uses `supportedStrategiesFor(box)` / `supportedIsolationsFor(box)`; the link view shows a role select when `rolesFor` has more than one candidate)
  - `apps/web/lib/workspace/store.ts` (`connect(from, to, role?)`, `setLinkRole(key, role)`)
  - `apps/web/lib/content/presets.ts` (05–08 `available: true`)
- Modify (tests): `apps/web/test/{presets,inspector,store}.test.ts(x)`, `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: `rolesFor`, `canConnect(d, from, to, role?)`, `supportedStrategiesFor`, `PRESETS` (Task 24).
- Produces:
  - `WorkspaceState.connect(from: string, to: string, role?: Role): ConnectResult`
  - `WorkspaceState.setLinkRole(key: string, role: Role): ConnectResult` (it re-checks with `canConnect` on the design without that link)
  - Connections option labels: `"<id> (<role label>)"`, one per valid role

- [ ] **Step 1: Write the failing tests:**

```ts
// presets.test.ts (P4's): replace the first test's availability line and the 05 link expectation
expect(PRESETS.filter((p) => p.available).map((p) => p.id)).toEqual(PRESET_IDS.slice(0, 8));
expect(workspaceHref("05-group-commit", null, "/sim/flashsale/")).toBe("/sim/flashsale/#preset=05-group-commit");
expect(workspaceHref("09-waiting-room", null, "/sim/flashsale/")).toBeNull();
// store.test.ts
test("setLinkRole switches checkout→pg from stock_store to order_store when allowed", () => { /* preset 08, drop checkout→pg, connect checkout→pg (order_store), setLinkRole(key, "stock_store") → { ok: false, reason: "checkout already has a stock store (kv)." } */ });
// inspector.test.tsx
test("a memcached box offers only DECR", () => { /* render preset 08 with kv.flavor = memcached; the strategy radio cards list only "DECR" */ });
test("connections offer one option per valid role", () => { /* preset 08 without checkout→pg: options include "pg (order store)" and no "pg (stock store)" */ });
```

  Add to `apps/web/e2e/workspace.spec.ts`:

```ts
test("preset 08 runs from a deep link and shows its checks", async ({ page }) => {
  await page.goto("/sim/flashsale/#preset=08-redis-queue");
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByTestId("run-status")).toHaveText(/Done/, { timeout: 60_000 });
  await expect(page.getByRole("heading", { name: "Payment ↔ order match" })).toBeVisible();
});
test("a cache box connects as a lock backend through the role picker", async ({ page }) => {
  // preset 02: add "Cache / KV" via ⌘K, select checkout, Connect to "cache-kv-1 (lock backend)", then a link row "→ cache-kv-1 · lock backend" is visible
});
```

  Use the existing spec's selectors (`run-status` or its equivalent) where they differ. Do not add new test ids unless one is missing.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test`. Expected: FAIL, on the new expectations.
- [ ] **Step 3: Implement the Interfaces above.**
- [ ] **Step 4: Verify.** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH make e2e`. Expected:
  - all pass;
  - P4's crawl/sitemap/seo specs still pass with the four newly linked presets;
  - the visual snapshot is unchanged (preset 01);
  - axe finds no violation on the workspace with preset 08.
- [ ] **Step 5:** Biome-format the touched files. Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 26: Box reference pages: real Settings for the P2b kinds

**Files:**
- Modify: `sims/flashsale/content/boxes/{cache_kv,connection_pooler,distributed_sql,mysql,nosql,outbox_relay,queue_stream,reconciler,reservation_expiry,worker}.mdx` (replace each "Planned: …" Settings paragraph with a list of the real fields); `checkout.mdx`, `payment.mdx`, `postgres.mdx` (add the P2b fields and strategies); `order_saga.mdx` (remove `available_from`; Settings becomes "Planned (arrives in P9): …", per C3)
- Create: `apps/web/test/box-settings.test.ts`

**Interfaces:**
- Consumes: `schema/generated/flashsale-params.schema.json` (Task 2).
- Produces: under H2 "Settings", each page lists every schema field of its kind as `` - `field`: meaning (unit) ``, in schema order. Nested unions (`flavor`, `broker`, `mode`, `replication`, `strategy`) list their variants and variant fields. Facts must come from the spec or the research notes (C2). Model parameters marked **(proposal)** in this plan are labelled "model parameter".

- [ ] **Step 1: Write the failing test** `apps/web/test/box-settings.test.ts`:

```ts
import params from "../../../schema/generated/flashsale-params.schema.json";
const P2B = ["cache_kv", "connection_pooler", "distributed_sql", "mysql", "nosql", "outbox_relay", "queue_stream",
  "reconciler", "reservation_expiry", "worker"] as const;
test.each(P2B)("%s settings document every schema field", (kind) => {
  const branch = (params.$defs.BoxSpec.oneOf as { properties: Record<string, { const?: string }> }[])
    .find((b) => b.properties.kind.const === kind)!;
  const page = readFileSync(`../../sims/flashsale/content/boxes/${kind}.mdx`, "utf8");
  const settings = page.split(/^## Settings$/m)[1]?.split(/^## /m)[0] ?? "";
  expect(settings).not.toMatch(/^Planned/m);
  for (const f of Object.keys(branch.properties).filter((k) => k !== "kind")) expect(settings, `${kind}.${f}`).toContain(`\`${f}\``);
});
test("order_saga is not promised for P2b", () => {
  expect(readFileSync("../../sims/flashsale/content/boxes/order_saga.mdx", "utf8")).not.toMatch(/available_from/);
});
```

- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/box-settings.test.ts`. Expected: FAIL (the pages still say "Planned").
- [ ] **Step 3: Write the Settings sections.** Use only facts already in the page's sources, the spec or the research notes.
- [ ] **Step 4: Verify.** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/content apps/web/test`. Expected: PASS. P4's content-schema and content-files tests still accept every frontmatter block, and `order_saga` is fine without `available_from`.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 27: Performance smoke, docs, full CI

**Files:**
- Modify: `sims/flashsale/model/tests/perf.rs` (+1 test), `CONTRIBUTING.md` (repo map: the new `src/` modules, `testdata/flashsale/box-defaults.json`, the new scenario, golden and conformance files; a note that P6a's real-infra test reads only `conformance/flashsale.json`)

**Interfaces:**
- Consumes: everything.
- Produces: the P2b perf baseline in the report.

- [ ] **Step 1: Write the test:**

```rust
#[test] #[ignore] fn preset_08_under_one_second() {
    let req = request(preset("08-redis-queue"), scenario_file("alibaba-2012-mini"), "000000000000002a", 60_000);
    let t = std::time::Instant::now(); let r = run(&req); let el = t.elapsed();
    println!("preset 08: {} events in {el:?}", r.summary.events_processed);
    assert!(el < std::time::Duration::from_secs(1), "{el:?}");
}
```

- [ ] **Step 2: Run** `make perf`. Expected: PASS, with both perf lines printed. Record them in the report.
- [ ] **Step 3: Update** `CONTRIBUTING.md` as listed.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0 (fmt, strict clippy, schema-check, Rust + wasm + JS tests, typecheck, lint, e2e on 3 browsers). Go targets are not part of `make ci` until P6a Task 17 adds them; if they are present by then, they pass unchanged, because P2b touches no Go code.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

There is one shared working tree. "Parallel-safe" means disjoint files **and** that neither task's commands compile, build or read (`--locked`, `make engine-assets`, the `apps/web` build) anything the other task is editing (the P2a ledger's rule).

- **Wave 1:** Task 1 alone. Every other task compiles `failcraft-schema`.
- **Wave 2:** Task 2 ∥ Task 3.
  - Task 2 compiles only the schema crate and writes generated files.
  - Task 3 edits only the sim crate and `testdata/flashsale`.
  - Neither touches `Cargo.lock`.
- **Wave 3, the engine lane:** Tasks 4 → 5 → … → 22, strictly sequential. They share `sql/`, `model.rs`, `metrics.rs`, `validate.rs` and `tests/common`, and every `cargo test -p failcraft-sim-flashsale` compiles all of them.
- **Beside the engine lane:** Task 26, any time after Task 2. It edits only `sims/flashsale/content/boxes` and `apps/web/test/box-settings.test.ts`, and runs only `apps/web` vitest, which reads no engine output. **It must finish before Task 23 starts**, because Task 23's `make test`/`make e2e` build `apps/web` from that content.
- **Wave 4:** Task 23 alone. It runs `make goldens`, `make test` and `make e2e`.
- **Wave 5:** Task 24, then Task 25. Task 25 consumes Task 24's exports, and both build `apps/web`.
- **Wave 6:** Task 27 alone (`make ci`).
- **Cross-phase exclusivity:**
  - P3b and P10 tasks that edit `sims/flashsale/ui` or `apps/web/components/workspace` never run during Tasks 24–25. Conflict-check with the P3b plan before dispatch.
  - P2d tasks touch the same sim crate. They run only between P2b engine tasks, never during one (the lanes ledger's "P2d alongside P2b" means interleaved, not concurrent).
  - P6a/P6b Go tasks may run beside any P2b task except Tasks 23 and 27, which run workspace-wide gates.
- **Not parallel, although their files are disjoint:**
  - Task 2 ∥ Task 26: Task 26's test reads the schema JSON that Task 2 writes.
  - Task 24 ∥ the engine lane: `make engine-assets` builds the sim crate mid-edit.

**Blocks execution:** none. **Watch items:**
- The Go reference values in Task 15 need `go` on `PATH` (installed for `services/`).
- Task 3's capability matrix may change after the vendor-doc check (TiDB `SKIP LOCKED`, YugabyteDB RC). If so, the Task 3 test expectations change with it, and the change is reported.
- Task 22's oversell comparisons are qualitative. If a seed makes one flaky, pin the observed values in the report rather than loosening an assertion.

## Self-review notes

**Spec coverage (roadmap row P2b, §7.2–7.3, §7.5, §7.7):**

| Area | Covered by |
|---|---|
| MySQL: RR default, gap/next-key locks and deadlocks, silent lost updates, the >200-waiter deadlock rule and detection slowdown | Task 5 (D4) |
| Row per unit + `SKIP LOCKED` + TTL reservations (preset 06) | Tasks 6, 21, 23 |
| Bucketed stock, uneven drain → false sold-out (preset 07) | Tasks 7, 23 |
| Group commit / single coalescing writer (preset 05) | Tasks 8, 23 |
| Distributed SQL: Raft-leader hot row, conflicts/retries, timestamp service | Task 9 |
| NoSQL: DynamoDB ~1,000 writes/s per item → buckets; Cassandra LWT collapse with unknown outcome | Task 10 (Aerospike stays "later" per research) |
| PgBouncer and other poolers: pool wait, transaction-mode breakage (session advisory locks), pinning | Tasks 11, 13 |
| Read replicas with lag | Task 12 |
| Valkey/Redis: single thread, slow Lua stalls all, Lua reservation, failover losing acked writes; Memcached `decr` clamp | Tasks 13, 14 (eviction → P2c, stated in Out of scope) |
| Queues: Kafka (partitions, hot partition, classic vs KIP-848 rebalance, lag, share groups), RabbitMQ (delivery limit, prefetch, memory alarm), NATS (AckWait, MaxAckPending), Redis Streams (PEL/XAUTOCLAIM), SQS (visibility timeout) | Tasks 17–19 (idempotent producer, publisher confirms, NATS dedup → P2c) |
| Worker: consumption, crash mid-job, poison messages, idempotent vs not | Tasks 17, 18 |
| Outbox relay: poll interval vs DB load, CDC lag, duplicates after restart | Task 20 (the WAL disk-fill when the connector is down needs the P2c fault; `wal_retained_rows` is the hook) |
| Reconciler: cache↔DB drift and payment↔order repair, schedule vs drift window | Task 22 |
| Reservation TTL + expiry, late payment → refund | Task 21 |
| Lock strategies: Redis `SET NX PX` incl. GC pause + no fencing; PG advisory | Task 13 |
| Full fakepay: Stripe idempotency incl. stored 500s, webhooks (dup, out of order, delayed), authorise vs capture, Adyen/UPI pending + status checks, Razorpay late auth + auto-void, unknown outcome, latency/decline/5xx/429 knobs | Tasks 15, 16 (the outage knob → P2c fault) |
| §7.7 typed roles, capability matrix filled from vendor docs, editor validation | Tasks 3, 24, 25 |
| §7.5 checks with refunds; witnesses for the new paths | Tasks 16, 23 |
| Presets 05–08, goldens, conformance vectors | Tasks 3, 23 |
| Workspace UI for the new kinds (palette, inspector, roles) | Tasks 24, 25 |
| Content contract (`available_from: "P2b"`) | Task 26 |

**Type consistency,** checked by name across tasks:

- **Topology:** `StoreTopo`, `StoreCfg::{strategy, isolation, kind_name, is_sql, max_connections, replication}`, `CheckoutTopo.{store, db, pooler, queue, lock_backend}`, `WorkerTopo`, `RelayTopo`, `ReconcilerTopo`, `ExpiryTopo`, `FaultTopo` (Task 3).
- **Engine internals:** `StockTable::{new, rows_of, sku_of, claim, release, row_sum}`, `Layout`, `LockMode`, `RowLock::request_mode`, `Rules`, `rules()` (Task 4); `GapLocks` (Task 5); `Coalescer` (Task 8); `ItemBuckets`, `LwtQueue` (Task 10); `Pooler`, `PoolerView` (Task 11); `Replicas`, `replica_value` (Task 12).
- **KV:** `Kv`, `KvOp::{SetNx, CompareDel}` (Task 13) then `KvOp::{Reserve, Decr, Incr, SetStock}` (Task 14); `KvReply`, `KvView`, `kv_view`.
- **Payments:** `Provider`, `PayReq`, `PayStatus`, `Reply`, `Start`, `Completion`, `Draws`, `Probs`, `GoPcg`, `conformance_draws` (Task 15); `Caller`, `PayResult`, `Effect::PayResult` (Task 16).
- **Async:** `Msg`, `MsgKind`, `Queue`, `QueueView`, `Effect::PublishAck`, `Worker`, `Job` (Task 17); `Partitions`, `Pel`, `partition_of` (Task 19); `Relay`, `RelayView` (Task 20).
- **Test helpers:**
  - Task 4: `design`, `checkout_box`, `pg_box`, `store_run`, `counter`, `gauge_last`, `buyers`
  - Task 5: `store_run_with`, `double_click_with`
  - Tasks 8–10: `wide`, `first_second_confirmed` (moved to common)
  - Task 11: `pooled`, `wide_checkout`
  - Task 14: `kv_stock`, `kv_run`
  - Task 16: `paid`, `pay_counter` (moved to common in Task 21)
  - Task 17: `async_design`, `rabbit`, `go`, `max_gauge`
  - Task 18: `nats`, `sqs`, `worker_patch`
  - Task 19: `kafka`, `streams`
  - Task 20: `outbox_design`
  - Task 22: `drop_box`
  - Preset 08 box indices: `[buyers 0, lb 1, checkout 2, kv 3, pg 4, relay 5, orders 6, worker 7, pay 8, recon 9, expiry 10]`. `store_run` designs: `[buyers 0, checkout 1, store 2]`.
- **Event trace kinds** follow D24 exactly (12–37), with no reuse.

**Proportion:** about 2,700 lines (27 tasks), against a spec section of about 190 lines plus two research files. Most of the length is the test code: each test pins a spec behaviour that no signature determines. Function bodies appear only for `GoPcg`'s DXSM step (bit-exactness) and the Go reference program.

**Rulings to surface (owner-visible):**

- D1: P2a goldens stay byte-identical. New metrics register by the counter/gauge rule.
- D2: one stock store, one order store.
- D3: claims-based truth.
- D4: `deadlock_check_ns` default 1000 **(proposal)**.
- D5: `on_empty`, and all unit rows exist from the start.
- D7: group commit as a store-side coalescing writer.
- D9: NoSQL autocommit per operation.
- D13: instantaneous failover.
- D14: the model keeps P2a's payment draw order; only the conformance harness uses the Go PCG.
- D17: three order paths, and async `ok` means "accepted".
- D21: `Scenario.faults` lands in P2b with `failover` only.
- Order saga moves to P9 (Task 26).
- **Carried to P6c:**
  - render the new payment knobs into fakepay's config (P6a's renderer ignores them today);
  - align Go fakepay's draw order with D14 (outcome draws first) if model↔real per-key parity is ever needed for non-uniform latencies;
  - real services for presets 05–08 emitting the D23 metric IDs.
