# P2a architecture brief: FlashSale core (exact engine)

This brief is the input to the P2a implementation plan. It records the controller's design decisions. Where it says *planner decides*, the plan picks and documents.

**Binding authority:**
- Spec: `2026-11-29-failcraft-design.md`. Mainly §7 FlashSale, §7.5 checks, §7.7 typed roles/capabilities, §8.3 simulation contract, §8.4 engines.
- P1 contracts, as amended by the P1 final-review fix wave.

## Scope of P2a (delivers working, testable software on its own)

1. **FlashSale schema types and validation**
   - Design graph with typed roles and a capability matrix.
   - Scenario.
2. **Exact model of the core request path**
   - Buyers → Load balancer → Checkout replicas (threads + DB connection pool) → Postgres stock store → Payment gateway (simple).
   - Strategies 1–4: naive read-modify-write, `SELECT … FOR UPDATE`, optimistic + retry, conditional `UPDATE`.
   - Isolation levels: READ COMMITTED, REPEATABLE READ, SERIALIZABLE (Postgres semantics).
3. **Correctness checks and witnesses**
   - All six §7.5 checks (oversold, undersold, duplicates, per-user limit, payment↔order, fairness), exact.
   - Witness events.
4. **Data and tests**
   - Presets 1–4 as data files with a default scenario.
   - Qualitative preset tests.
   - An analytic lock-throughput test.
   - Goldens (both hashes) that are browser-iterated via the generic runner.
5. **Wiring**
   - Registered as sim `"flashsale"` in the shared registry.
   - Wasm.
   - Exported JSON Schema plus generated TS types.

**Out of P2a:**
- MySQL, distributed SQL, PgBouncer, replicas, Valkey/Lua, queues/workers/outbox/reconciler, reservation TTL/expiry, lock strategies, presets 5–8 → **P2b**
- Edge (CDN, WAF, rate limiter, waiting room, lottery), bots, the fault timeline, presets 9–10 → **P2c**
- Kubernetes boxes → **P2d**
- Flow engine → **P5**

The schema must be shaped so these add as **new enum variants**, not rewrites.

## Schema (crate `failcraft-schema`, new module `flashsale`)

- **Params:** `RunRequest.params` for sim `"flashsale"` is `FlashSaleParams { design: Design, scenario: Scenario }`. Both are `deny_unknown_fields`, per ruling R17.
- **Design:**
  - `Design { boxes: Vec<BoxSpec>, links: Vec<Link> }`
  - `BoxSpec { id: BoxId, #[serde(flatten)] config: BoxConfig }`
  - `BoxConfig` is internally tagged `#[serde(tag = "kind", rename_all = "snake_case")]`.
  - `BoxId` is a validated string: `^[a-z][a-z0-9-]{0,31}$`.
- **P2a box kinds:**

  | Kind | Fields |
  |---|---|
  | `buyers` | Anchor box. Traffic behaviour lives in the scenario |
  | `load_balancer` | `{ algorithm: round_robin \| least_conn \| p2c }` |
  | `checkout` | `{ replicas: u32, threads_per_replica: u32, pool_size: u32, app_time: Dist, idempotency: bool, per_user_limit_check: none \| naive \| unique_constraint, db_timeout_ms: u32, retry: RetryPolicy }`. The retry policy covers DB errors such as 40001 and timeouts |
  | `postgres` | `{ isolation: read_committed \| repeatable_read \| serializable, max_connections: u32, cpu_cores: u32, stmt_time: Dist, commit_time: Dist, strategy: StockStrategy }`. Per spec §7.3, **the strategy lives on the stock-store box** |
  | `payment` | `{ latency: Dist, fail_prob: f64, timeout_ms: u32 }`. Simple in P2a; full fakepay semantics come in P2b |

- **Links and roles:**
  - `Link { from: BoxId, to: BoxId, role: Role }`.
  - `Role` is one of `http`, `stock_store`, `payment_provider`.
  - P2b and later append further roles (`order_store`, `cache`, `queue_producer`, `queue_consumer`, `lock_backend`, `ratelimit_backend`, …).
- **Strategies:** `StockStrategy` is internally tagged: `naive_rmw`, `select_for_update`, `optimistic { max_retries: u32 }`, `conditional_update`.
- **Retries:** `RetryPolicy { max_attempts: u32, backoff: none | fixed{ms} | exponential{base_ms, cap_ms} | full_jitter{base_ms, cap_ms} }`.
- **Scenario:**
  - `Scenario { skus: Vec<Sku>, buyers: BuyersSpec, payment_window_ms: u32 }`.
  - Faults are reserved; add `faults: Vec<Fault>` in P2c and keep the field absent until then.
  - `Sku { id: String, stock: u64, per_user_limit: Option<u32> }`. In P2a every buyer targets SKU 0; multi-SKU selection comes later.
- **Buyers:**
  - `BuyersSpec { count: u32, arrival: spike{window_ms} | uniform{window_ms} | waves{count, window_ms, gap_ms}, double_click_prob: f64, double_click_delay: Dist, think_time: Dist, retry: RetryPolicy }`.
  - The client-side retry applies to errors and timeouts, never to "sold out".
- **Units:** milliseconds as integer config fields; `Dist` values are in ns, as in P1.
- **Exports:** add `flashsale-params.schema.json` to the export and to the TS types.

## Validation (target-agnostic, in the sim crate)

- **Shared rules:** the P1 shared validator covers schema version, buckets, the duration cap, and engine kind (`exact` only in P2a).
- **Graph rules:**
  - exactly one `buyers` box;
  - every `checkout` is reachable from `buyers` via `http` links, possibly through one or more `load_balancer`s;
  - each `checkout` has exactly one `stock_store` link to a store box and at most one `payment_provider` link;
  - no cycles;
  - box ids are unique;
  - links reference existing boxes;
  - role compatibility comes from a static table: (from kind, role, to kind) → allowed.
- **Capability matrix:**
  - Data table: each store kind → its supported strategies and isolation levels. Postgres supports all P2a strategies and levels.
  - Validation fails with `"<box-id>: strategy <x> not supported by <kind>"`.
  - P2b extends the table.
- **Value checks:** probabilities in [0, 1]; counts > 0; `replicas × pool_size ≤ 100_000`; `buyers.count ≤ 5_000_000`.
- **Errors:** human-readable and naming box ids. No panics.

## Exact model semantics (crate `failcraft-sim-flashsale`, path `sims/flashsale/model`)

### Entities

- Entities live in index-based slabs (`Vec`), with `u32` ids. There is no per-event heap allocation in the hot path.
- **Buyer:** arrival rank, behaviour stream.
- **Attempt:** buyer, attempt number, idempotency key = (buyer, intent), state.
- **Transaction:** attempt, snapshot version, held locks, connection.

### Load balancer, checkout and Postgres resources

- **Load balancer:** picks a checkout replica.
  - `round_robin`: deterministic.
  - `least_conn`: lowest in-flight count; ties go to the lowest index.
  - `p2c`: two draws from the LB's own stream.
- **Checkout replica:**
  - A FIFO thread queue: the request waits while all threads are busy.
  - `app_time` is CPU time.
  - The request then acquires a DB connection from the replica pool, FIFO. Record the `pool_wait` metric.
- **Postgres resources:**
  - A `max_connections` connection gate. Above the limit, connect fails with error `too_many_clients`, which counts as a client error and is retryable.
  - `cpu_cores` FCFS servers for statement and commit service times. Lock waits do not consume CPU.

### Locks and versions

- Locks are per-row (per SKU) in a FIFO wait queue, held until commit or abort.
- Each row stores `(value, version, last_commit_seq)`. Every committed write increments `version`.

### Strategies (per transaction, Postgres semantics)

- **`naive_rmw`:**
  1. `SELECT` reads `(v, ver)` with no lock.
  2. App round trip (`app_time`).
  3. If `v > 0`: `UPDATE SET stock = v − 1`. This takes the row lock (waiting if needed) and writes the literal value.
  4. Insert the order.
  5. `COMMIT` releases the lock.
  - Under READ COMMITTED this produces **lost updates**.
  - Under REPEATABLE READ or SERIALIZABLE, if the row version is greater than the snapshot version when the UPDATE executes, the result is **40001**: abort, then retry per policy.
- **`select_for_update`:**
  1. `SELECT … FOR UPDATE` acquires the row lock (FIFO wait) and reads the current value.
  2. App round trip.
  3. If `v > 0`: `UPDATE stock = v − 1`.
  4. Insert the order.
  5. `COMMIT`.
  - The lock is held across the app round trip. This is correct, and throughput ≈ 1 / E[hold].
- **`optimistic`:**
  1. `SELECT` reads `(v, ver)`.
  2. App round trip.
  3. `UPDATE … WHERE version = ver` takes the row lock while executing. If the version changed, 0 rows are affected: abort and retry, up to `max_retries`. The retry counter metric records these.
- **`conditional_update`:**
  1. `UPDATE … SET stock = stock − 1 WHERE stock ≥ 1` takes the row lock (FIFO).
  2. Under READ COMMITTED the WHERE is re-evaluated on the latest committed version after the wait. 0 rows → "sold out".
  3. Under REPEATABLE READ or SERIALIZABLE, a row changed since the snapshot → 40001 → retry.

### Payment and restore

- After the decrement transaction commits (with the order created as pending), call payment: latency, failure probability, timeout.
- **On success:** confirm the order. This is a short transaction that doesn't touch the stock row.
- **On failure or timeout:** cancel the order and **restore** stock with the same strategy's write path. A naive restore can also lose updates, which produces **undersell**.

### Idempotency and per-user limits

- **Idempotency on:** before work, check the idempotency table. A completed key returns the stored result. An in-flight key waits for the result.
- **Idempotency off:** duplicates proceed independently.
- **Per-user limit:**
  - `naive`: read the buyer's order count, then insert. This is racy and can violate the limit.
  - `unique_constraint`: correct; the second insert fails with error `unique_violation`.
  - `none`: no check.

### Buyer behaviour

- Arrival from the arrival pattern. Ranks follow arrival order, with ties broken by buyer id.
- Optional double-click: a second request with the **same key** after `double_click_delay`.
- Client retries per the buyer `RetryPolicy` on error or timeout. "Sold out" stops the buyer.

### Determinism

- RNG via keyed streams:
  - `"arrivals"`;
  - a per-buyer stream `buyer/{id}`, created with the fix wave's uncached `Ctx::stream`;
  - per-box streams `box/{id}/…`.
- **Common random numbers:** buyer behaviour draws never depend on the design.
- **Trace keys:** they encode entity identity, e.g. `splitmix64(kind << 56 ^ attempt_id << 24 ^ box_index)`. Per the P1 rule, swapping winners must change the hash.

## Truth, checks, witnesses

- **Ground truth:**
  - initial stock;
  - confirmed orders per SKU;
  - captured payments;
  - the true remaining stock at every instant (truth counter, separate from the row value).
- **Checks** (`sim_summary.checks: [{ id, status: pass|fail|warn, value, witnesses: [[event_id…]] }]`):
  - `oversold`: confirmed minus initial stock, floored at 0.
  - `undersold`: "sold out" responses issued while true remaining stock was greater than 0. Witnesses are those rejections.
  - `duplicate_orders`: more than one confirmed order per idempotency key. Witnesses are the order events.
  - `per_user_limit`: buyers above the limit, with their order events.
  - `payment_order_match`: a capture with no confirmed order, or a confirmed order with no capture.
  - `fairness`: the share of winners whose first-arrival rank was within the first `stock` unique buyers. `warn` below 90%, `pass` otherwise (*planner may refine*).
- **Lost-update witnesses (naive):** each write records the version it read. When a commit overwrites a version it did not read, the witness is `[read_A, read_B, write_A, write_B]`. This is what powers "why it oversold".
- **Event retention:**
  - At most 100 witnesses per check.
  - Witness events are stored in `sim_summary.witness_events: [DomainEvent]`.
  - A bounded ring of recent domain events serves debugging. It is not part of the output contract in P2a.
- **DomainEvent:**
  - Fields: `{ id: u64, t_ns: u64, box: BoxId, buyer: u32, attempt: u32, kind }`.
  - `kind` is tagged: `arrive | read{sku, value} | write{sku, value} | lock_wait{sku} | lock_acquire{sku} | commit | abort{reason} | order_created{order} | payment_captured | payment_failed | rejected{reason} | restored{sku, value}`.
  - Add it to the schema and export it.

## Metrics (shared IDs, registered once with handles)

- Per box:
  - `requests_total{box,outcome}`
  - `latency_ns{box}` (end-to-end, on the buyers box)
  - `queue_depth{box}` (gauge)
  - `pool_wait_ns{box}`
  - `lock_wait_ns{box,sku}`
  - `lock_waits_total{box}`
  - `db_connections{box}` (gauge)
  - `cpu_busy{box}` (gauge: busy cores)
  - `errors_total{box,code}` (`40001`, `timeout`, `too_many_clients`, `unique_violation`)
  - `retries_total{box}`
- Per SKU: `stock_remaining{sku}` (row value gauge), `stock_true{sku}` (truth gauge), `orders_confirmed_total{sku}`, `oversold_units{sku}` (gauge).

## Presets, scenario, goldens, conformance

- **Presets:** `testdata/flashsale/presets/0{1..4}-*.json`, each holding a Design.
- **Default scenario:** `testdata/flashsale/scenarios/alibaba-2012-mini.json`. 2,000 buyers, 500 stock, a 2 s spike, 2 checkout replicas × 8 threads × pool 10, Postgres with 4 cores and RC isolation, plausible ms-scale service times (*planner chooses and documents values*).
- **Qualitative tests** (`sims/flashsale/model/tests/presets.rs`), all on the default scenario:
  - #1 oversold > 0, with lost-update witnesses present;
  - #2 oversold == 0, and p99 latency greater than #4's;
  - #3 oversold == 0, with `retries_total` > 0;
  - #4 oversold == 0.
  - Under REPEATABLE READ: #1 → no oversell, but `errors_total{code="40001"}` > 0.
  - Naive restore with payment failures injected (`fail_prob` 0.2): undersold > 0 is possible. *Planner picks a seed and parameters that demonstrate it deterministically.*
- **Analytic test:** for `select_for_update` with one row and saturating load, the commit rate is within ±10% of 1 / E[lock hold], computed from the configured mean service times.
- **Goldens:** `testdata/goldens/flashsale-presets.json`, presets 1–4 with both hashes. The P1 harness picks it up automatically: Rust, wasm, client, and e2e via the generic runner.
- **Conformance vectors:** `testdata/conformance/flashsale.json`, the expected qualitative outcome per preset, to be reused by P6 real mode.
- **Performance smoke:** a release-mode test that runs the default 2,000-buyer scenario and asserts it finishes in under 1 s. It catches disasters, and the real target of < 200 ms is tracked in P2 perf work. Mark it `#[ignore]` if CI timing makes it flaky; the planner decides how to run it.

## Wiring

- Register `"flashsale"` in the shared registry crate created by the fix wave. EngineInfo `sims` then lists both.
- Schema export plus TS types for every new type.
- Keep `/lab/toy` as is. No new UI in P2a; P3 builds the workspace.
