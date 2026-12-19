# Failcraft P6c: Real Mode for Presets 05–10 (Async, Stores, Edge) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `failcraft up flashsale --design 5` … `--design 10` start real containers for every box the preset uses. `failcraft run` sends the model's own buyers through them. The shared Rust checks then grade the result, and the spec §8.9 key effects reproduce on a 16 GB laptop:

- #6: no oversell and no single hot lock.
- #7: false "sold out".
- #8: failover loses confirmed writes, and the reconciler repairs the drift.
- #9: fairness differs by queue mode.
- #10: demand is decoupled from inventory.

Plus #5, which the spec table does not list: batching N decrements into one.

**Architecture:**

- **New Go services**, all in the existing `failcraft-services` image. Each has its own `cmd/`, and the shared boilerplate lives in `svc.Main`:
  - `worker`, `outbox-relay`, `reservation-expiry` and `reconciler` are the async back office for presets 06 and 08;
  - `waitingroom`, `lottery` and `botfilter` are in-path HTTP gates for presets 09 and 10. They share `internal/gate`: a reverse proxy, HMAC admission tickets, and one policy per box kind.
- **Checkout gains a `Stock` interface.** It has five implementations: the landed strategies 1–4, `group_commit`, `bucketed`, `row_per_unit`, and a Valkey (`cache_kv`) stock store with a separate order store. That last one supports the sync, outbox and direct-queue paths.
- **Compose gains** Valkey 9.1 (with async replicas wired through Toxiproxy, so replication lag is real and injectable), RabbitMQ 4.4 (the spec's default queue: quorum queues, delivery limit, DLQ) and PgBouncer 1.26.
- **The CLI:**
  - renders the new kinds;
  - resets and snapshots every stock layout (single row, unit rows, buckets, Valkey);
  - polls the new gauges;
  - waits for async work to settle;
  - runs a `failover` fault taken from `Scenario.faults`;
  - and its generator follows the gate protocol (queued → poll, entered → come back at the draw).
- **Rust:** `real.rs` maps refunds, the Valkey value and the gate outcomes onto the same `CheckFacts`, so §7.5's shared check code judges every preset.

**Tech Stack:**

| Area | Tools |
| --- | --- |
| Go | Go 1.26, already in use: pgx v5, failsafe-go, hdrhistogram-go, OpenTelemetry, testcontainers-go |
| New Go modules | `github.com/valkey-io/valkey-go` (Apache-2.0); `github.com/rabbitmq/amqp091-go` (BSD-2-Clause); `testcontainers-go/modules/{valkey,rabbitmq}` (MIT, tests only) |
| Rust | toolchain 1.99.1. No new crates; `Cargo.lock` unchanged, so every cargo command uses `--locked` |
| Images (pinned by digest with `cmd/pin-images`) | `docker.io/valkey/valkey:9.1-alpine` (BSD-3-Clause); `docker.io/library/rabbitmq:4.4-management-alpine` (MPL-2.0); `docker.io/edoburu/pgbouncer` at the latest `v1.26.x` tag (PgBouncer is ISC, the image's build files MIT) |

- **Library versions:** the latest stable release at execution time (spec §16), recorded in `go.mod`.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §7.1–7.5, §7.7, §8.7, §8.8 and §8.9 (definition of done), plus §5 and §10.

**Related plans:**

- [roadmap](2026-11-29-failcraft-roadmap.md);
- [P6a](2026-11-29-failcraft-p6a-real-mode-core.md), whose code this plan extends, with rulings P6a-1…32 in `.superpowers/sdd/2026-11-29-failcraft-p6a-real-mode-core/progress.md`;
- [P2b](2026-11-30-failcraft-p2b-flashsale-stores-async.md), the model semantics for presets 05–08. It was read on 2026-11-30 while still being written: D1–D25 and Tasks 1–13 existed;
- P2c, the model semantics for 09–10: **no plan yet**, see "Assumed contracts";
- [P6b](2026-11-30-failcraft-p6b-real-mode-own-instance.md), which shares the fakepay, fault and `real.rs` files. Read on 2026-11-30; see "From P6b".

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Cloud and Kubernetes:**
  - Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d` or `minikube` against the owner's contexts.
  - Never read or modify `~/.kube/`, `KUBECONFIG` or `~/.config/gcloud/`.
  - P6c is Docker-only. Any future Kubernetes step must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/`, never `~/.kube`.
  - If a step seems to need cluster or cloud access, stop and report BLOCKED.
- **Subagents:** implementers and reviewers dispatch none.
- **Node:** prefix every pnpm/node/npx command, and every `make` target that calls pnpm (`cli`, `cli-assets`, `e2e-real`), with `PATH=/opt/homebrew/bin:$PATH` (Node 26). An RTK hook may rewrite a plain `pnpm lint`; use `make` targets or `rtk bypass pnpm lint`.
- **Licence:** Apache-2.0. Every new Go module and image must be OSI-licensed, and the new rows in `images.json` record their licence.
  - "Default container images must have OSI-approved licences … Never use Bitnami images" (§5).
  - "Images are pinned by digest" (§8.7, §10).
- **Only boxes in the design are started** (§8.7). The infrastructure sidecars stay Toxiproxy (always) and otel-lgtm (`--observability`).
- **Real-mode coverage (§7.7):** "any other valid design runs for real when every box and strategy in it has a real implementation. Otherwise the CLI labels it 'simulation only' and names the missing pieces." P6c names every unsupported kind, strategy, flavor and non-default setting, one line each.
- **Determinism:**
  - "the same design, scenario, seed and engine version must give identical results in every browser and in the CLI" (§5). The WASI build must keep reproducing every golden.
  - Service-side draws use Go `math/rand/v2` PCG, seeded from the run seed: `PCG(seed, replica)` per replica, or `PCG(seed, fnv64a(key))` per key, as in P6a D12.
  - The lottery draw sorts entrants by buyer id before it shuffles, so the same entrants always give the same winners.
- **Goldens:** no P6c task changes a golden or bumps the engine version (ruling P6a-27). Rust tasks prove neutrality with `cargo test --locked -p failcraft-registry --test golden`. A task whose change would alter a golden stops and reports under "Rulings needed".
- **P1 contracts:**
  - Rust types in `schema/` are the wire source of truth.
  - Real-mode wire enums (`Outcome`, `RequestKind`, `PaymentStatus`) are append-only, because their declaration order is hashed.
  - Metric IDs look like `name{k="v",...}`, with labels sorted, and real mode emits the **model's** IDs (P2b D23; P2c's table).
  - `u64` JSON values stay ≤ 2^53 − 1.
- **Go:**
  - Code is written test-first and tested with `go test -race`.
  - Integration tests are tagged `//go:build integration` and need Docker (OrbStack works). The definition-of-done tests are tagged `//go:build e2e`.
  - `make go-lint` stays clean.
  - Format with golangci-lint's formatters, `cargo fmt -p <crate>` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your testdata JSON>` (P6a-32).
- **Shared root files** (`Makefile`, `.gitignore`, `go.work`, `CONTRIBUTING.md`, `README.md`, `.github/workflows/ci.yml`, `cli/internal/images/images.json`, `services/go.mod`, `cli/go.mod`): re-read right before editing, make minimal targeted edits, never rewrite the whole file.
- **Security:** follow the installed `code-security` skill (`~/.claude/skills/code-security/rules/`: `command-injection`, `sql-injection`, `secrets`, `docker`, `race-condition`, `csrf`). In practice:
  - parameterized SQL only;
  - argv lists only;
  - every container runs non-root with `cap_drop: [ALL]` where the image allows it;
  - every new password and the gate key are random per stack, kept in the 0600 state file and passed through env only;
  - gate tickets are HMAC-SHA256, compared in constant time (`hmac.Equal`).
- **Real-mode limits:** P6a's limits (D9) stay. P6c adds:
  - at most 1,000,000 ledger entries per run, polls included; more fails the run with exit code 3;
  - at most one box of each kind (generalizes ruling P6a-16).

## Review Focus

The five inputs most likely to hurt a real user that no feature test would naturally cover. Each one has a pinned test in the owning task.

1. **A second run after a failover run.** The old primary is back, the Toxiproxy upstream still points at the promoted replica, and the replicas are out of sync. Run 2 must start from canonical roles and fully seeded stock, never from run 1's stale Valkey. Test: Task 17 `TestSecondRunAfterFailoverStartsClean`.
2. **Async leftovers from run 1:** unconsumed or dead-lettered messages, unsent outbox rows, pending orders with live expiry stamps, and a relay mid-tick. None may reach run 2, where `RESTART IDENTITY` reuses the order ids. Tests: Task 8 `TestResetPausesAndPurges`, Task 16 `TestResetClearsAsyncState`.
3. **Crash and redelivery duplicates.**
   - A worker that crashes after its commit but before its ack duplicates orders with `idempotent: false` and never with `idempotent: true`.
   - A relay that crashes after publishing but before marking the rows sent re-publishes them, and an idempotent worker absorbs the copies.
   - Tests: Task 8 `TestCrashAfterCommitDuplicatesOnlyWithoutIdempotency`, Task 9 `TestRelayCrashRepublishes`.
4. **A capture that races the hold's expiry.** Every order must end as exactly one of: confirmed with its unit sold, or cancelled with its unit free plus a refund when it was captured. Never a confirmed order on a freed unit, and never a capture left unrefunded on a cancelled order. Tests: Task 4 `TestConfirmAfterExpiryRefunds`, Task 10 `TestExpiryRacesConfirm`.
5. **Forged, expired, replayed or borrowed gate tickets** (a buyer reusing another buyer's admission cookie or lottery token). Each must be refused without reaching the origin. Tests: Task 12 `TestTicketForgeryAndReplay`, Task 13 `TestLotteryTokenSingleBuyer`.

Two more cases are pinned too:

- A run cut off with async work in flight settles for up to 30 s, then judges only settled state, or fails loudly (Task 16 `TestSettleWaitsForAsyncWork`).
- A poll storm that would exceed the ledger cap fails the run with exit 3 instead of exhausting memory (Task 20 `TestLedgerCapFailsLoudly`).

---

## Scope

| In P6c | Not in P6c (where it lands) |
| --- | --- |
| **Kinds:** `connection_pooler` (`pgbouncer`), `cache_kv` (`valkey`, strategy `lua_reservation`, `replication: none \| async`), `queue_stream` (broker `rabbitmq`), `worker`, `outbox_relay` (`polling`), `reservation_expiry`, `reconciler`, `waiting_room`, `lottery`, `bot_filter` | MySQL, distributed SQL, NoSQL, ProxySQL, RDS Proxy, Redis and Memcached flavors, Kafka/NATS/SQS/Redis Streams brokers, CDC relay (Debezium), CDN (Varnish), rate limiter, CrowdSec: **P9** (§12 step 8 lists them as catalogue breadth) |
| **Strategies:** `group_commit`, `row_per_unit` (both `on_empty` modes), `bucketed`, `lua_reservation` | `kv_decr`, `redis_lock`, `advisory_lock`, Postgres `replication`, checkout `stock_check`, `gc_pause`, `locking_read`, `payment_retry` > 1: named "simulation only", added when a preset or swap needs them |
| **Async paths (P2b D17):** sync, outbox, direct | Payment `capture: delayed`, `pending`, `webhooks`, `rate_limit_per_s`: **P6b** (fakepay async semantics) |
| **Faults:** `Scenario.faults` kind `failover` on a `cache_kv` with async replication | Every other P2c fault kind: **P6b** (the fault timeline) |
| **Definition of done:** presets 05–10, conformance replay of P2b's (and P2c's) vectors, RAM measurement | Predicted vs measured (**P7**); Kubernetes target (**P8**); the web UI (no change: real runs reuse P6a's `/lab/real/` and run files) |

## Planner decisions

- **E1. One binary per service, one image.**
  - `services/cmd/{worker,outbox-relay,reservation-expiry,reconciler,waitingroom,lottery,botfilter}`. The existing Dockerfile already builds `./cmd/...` into one image.
  - `svc.Main` holds the shared boilerplate: the `health` subcommand, `PORT`, `FAILCRAFT_CONFIG`, OTel and SIGTERM.
  - Separate commands keep the spec's service names (§8.8) and give parallel tasks disjoint files.
- **E2. Support rule.**
  - A design runs for real when it has at most one box of each kind (generalizing P6a-16); every box's kind, flavor, strategy and settings are on the P6c list; and the engine validates it. The engine already enforces P2b's role table and graph rules.
  - `topologyOK` is deleted: shape rules belong to the engine, and real mode adds only its own limits.
- **E3. Gates keep their state in memory and run one replica.** Real mode initially supports a single waiting-room datacenter. Multi-datacenter synchronization and overshoot remain simulation features.
- **E4. The bot filter uses Failcraft's probability-based detector.**
  - The controlled traffic generator supplies the actor type. The gate uses P2c's detection and false-positive probabilities with seeded identity draws.
  - CrowdSec (the §7.3 default) needs minutes of logs and cannot act on a 10 s spike deterministically. It lands with the edge alternatives in P9 (§12 step 8). **Ruling needed.**
- **E5. Valkey failover, with no Sentinel.**
  - Every replica replicates through a Toxiproxy proxy `replication-<kv>-r<i>`. At each run start, a latency toxic equal to the design's `replication.lag` mean (the jitter is its standard deviation, capped at the mean) makes the lag real.
  - The `failover` fault, in order:
    1. reads the primary's `stock:*` values through its published port;
    2. kills the primary container;
    3. sends `REPLICAOF NO ONE` to replica 0;
    4. repoints every client proxy for the kv (`stock_store-<kv>`) at `<kv>-r0:6379` with Toxiproxy `POST /proxies/{p}` `{"upstream": …}`;
    5. counts `failover_lost_writes_total{box}` = Σ_sku max(0, value on r0 − value on the old primary).
  - Cleanup only starts the killed container again. The next run's reset restores the canonical roles (Review Focus 1).
- **E6. RabbitMQ.**
  - Single node, quorum queue named after the queue box, with `x-delivery-limit = delivery_limit`. When `dead_letter` is set: `x-dead-letter-exchange ""` and the routing key `<box>.dlq` (a quorum queue).
  - `memory_alarm_msgs` maps to `x-max-length` with `x-overflow: reject-publish`, so a publisher sees a nack and retries after the checkout or worker backoff. This is a documented deviation: the model blocks the publisher instead.
  - Publisher confirms are always on, and a consumer's prefetch is the broker's `prefetch`.
  - The management API (`:15672`, loopback only) feeds the queue gauges.
- **E7. PgBouncer.**
  - The `edoburu/pgbouncer` env sets `POOL_MODE`, `DEFAULT_POOL_SIZE = pool_size`, `MAX_CLIENT_CONN = max_client_conn`, `MAX_PREPARED_STATEMENTS=200` (so pgx's prepared statements work in transaction mode, PgBouncer ≥ 1.21), `AUTH_TYPE=scram-sha-256` and `ADMIN_USERS=failcraft_app`.
  - The CLI's run lock stays a session advisory lock on its **direct** superuser connection to Postgres, never through the pooler (research: session locks leak under transaction pooling).
  - `pool_wait_ns{box=<pooler>}` is the latency of `BEGIN` plus the first statement as the checkout measures it. That is when PgBouncer assigns a server connection in transaction mode. This is a documented proxy measure.
- **E8. Group commit runs one coalescer per checkout replica,** and it records `batch_size{box=<store>}`.
  - The model has one writer per SKU at the store (P2b D7). With `replicas: 2`, real mode runs two writers on the hot row, and batches are about half the size.
  - Kept on purpose (like P6a-13): Postgres has no hook for a store-side writer, and a separate writer process adds a network hop the model lacks. The lesson, "N decrements in one statement", reproduces either way. `ponytail: per-replica writers; a single writer service if accuracy tracking (P7) shows the batch-size gap matters`.
- **E9. Async job admin protocol.** Every job service mounts:
  - `POST /admin/reset {"seed","payment_window_ms"}`: stop consuming, pause loops, purge its queue and DLQ, drop in-flight work, zero the metrics, reseed;
  - `POST /admin/start`: resume;
  - `GET /admin/state` → `{"pending": n}`: unacked plus ready messages for a worker, unsent outbox rows for a relay, and 0 for expiry and the reconciler;
  - and the P6a drain endpoint.
  - Checkouts accept `payment_window_ms` in their reset body too, to stamp `expires_at` (P2b D20). Run requests may vary it per run, so it cannot be fixed at `up` (P6a-13).
- **E10. Gate wire protocol.** The generator and the three gates agree on it; the spec leaves it to the builder:
  - `202 {"outcome":"queued","poll_after_ms":N}` with `Set-Cookie: fc_gate=<ticket>; HttpOnly; SameSite=Strict; Path=/`.
  - `202 {"outcome":"entered","retry_at_ms":T}`, where `T` is ms since the run start, with the cookie.
  - `200 {"outcome":"not_selected"}` and `403 {"outcome":"blocked"}` are terminal for the buyer.
  - An admitted request is proxied to the gate's `http` downstream unchanged, cookie stripped, under `context.WithoutCancel` (P6a-11).
  - The generator keeps one cookie value per buyer and re-sends the same checkout request, kind `poll`, at the hinted time.
- **E11. Gate run start.** The CLI sends `POST /admin/start` to each gate exactly at `t0`, and the gate takes its own receive time as time zero. No host and container clock comparison is needed: the error is the request latency, a few ms.
- **E12. Stock seeding.**
  - `units` holds every unit from the start (P2b's "no refilled pool").
  - `stock_buckets` splits the stock as P2b D6 does.
  - Valkey keys are `stock:{sku}`.
  - The SQL `skus` row is always seeded, because it holds `stock_initial` and `per_user_limit`.
- **E13. Idempotent worker insert.**
  - `orders.dedupe` (boolean) plus a partial unique index `ON orders (key) WHERE dedupe`. `idempotent: true` inserts `dedupe = true … ON CONFLICT (key) WHERE dedupe DO NOTHING`; `idempotent: false` inserts with `dedupe = false`.
  - Presets 01–04 keep observing duplicate orders, because their rows have `dedupe = false`.
- **E14. Soft crashes.**
  - `crash_prob` on a worker or relay simulates the crash in-process: close the AMQP channel (the broker requeues unacked messages), abandon the job at the drawn step, sleep `restart_ms`, reconnect.
  - This gives the model's restart timing (P2b D18/D19), which a Docker restart policy cannot. Kill faults still work through the fault path.
  - Draws: the crash decision and the step come from `PCG(seed, replica)`. Poison is `PCG(seed, fnv64a(message key)).Float64() < poison_prob`, so it is stable across redeliveries.

## Assumed contracts

### From P2b (reconciled on 2026-11-30 against its D1–D25 and Tasks 1–13; its Tasks 14–27 were not yet written)

| # | Contract | Status | Used by |
| --- | --- | --- | --- |
| B1 | Box kinds and configs exactly as P2b Task 1. `BoxConfig` gains `ConnectionPooler{flavor,mode,pool_size,max_client_conn,pin_prob}`, `CacheKv{flavor,cmd_time,script_time,strategy,replication}`, `QueueStream{broker,publish_time,deliver_time}`, `Worker{replicas,concurrency,pool_size,process_time,db_timeout_ms,retry,idempotent,crash_prob,restart_ms,poison_prob,payment_retry}`, `OutboxRelay{mode,crash_prob,restart_ms}`, `Reconciler{interval_ms,repair_stock,repair_payments,settle_after_ms}`, `ReservationExpiry{interval_ms,batch}`. `Broker::Rabbitmq{prefetch,delivery_limit,dead_letter,memory_alarm_msgs}` | Holds (P2b Task 1) | 3–11, 15 |
| B2 | `Role` gains `order_store, queue_producer, queue_consumer, lock_backend, outbox_source, upstream`; the role table as in P2b Task 3 (e.g. `connection_pooler -upstream-> SQL`, `relay -outbox_source-> DB`) | Holds (P2b Task 3) | 15 |
| B3 | Presets (P2b D25):<br>• `05-group-commit` = preset 04 + `pg.strategy {group_commit, max_batch 32, max_wait_us 500}`<br>• `06-row-per-unit` = 04 + `{row_per_unit, on_empty wait_locked}` + box `expiry`<br>• `07-bucketed` = 04 + `{bucketed, buckets 8, probes 1}`<br>• `08-redis-queue` boxes `buyers, lb, checkout, kv, pg, relay, orders, worker, pay, recon, expiry` (indices 0–10), on the outbox path<br>Scenarios `redis-failover.json` and `reservation-ttl-demo.json` | Holds, except the broker (PQ1) | 15, 18 |
| B4 | Group commit (D7): FIFO members, a window of `max_wait_us` from the first arrival, closed early at `max_batch`; at commit, unique violators first, then the first `min(remaining, row)` members get orders, the rest `sold_out`; `batch_size{box=<store>}` | Holds; real deviation E8 | 3 |
| B5 | Row per unit (D5): program `[CountUserOrders, ClaimSkipLocked, App, MarkReserved, InsertOrder, Commit]`; lowest free unit; `on_empty`; the restore frees only the order's unit | Holds | 4, 10 |
| B6 | Bucketed (D6): bucket `i` holds `stock/buckets` plus 1 when `i < stock % buckets`; the start bucket comes from a uniform draw; up to `probes` sequential conditional decrements; the restore goes to the order's own bucket | Holds | 3, 10 |
| B7 | Valkey atomically reserves requested stock. The synchronous and outbox paths retain that claim through order-store retries. The direct queue path retains it through producer retries. Terminal failures compensate the claim. Failover and drift use the separate `SkuOutcome.cache_value` and `stock_drift{sku}` fields. | Keep the SQL row observation separate from the cache value, as the Exact summary does. Retrying a known committed cancellation uses order-scoped compensation, and a broker NACK is distinguishable from a lost confirm. | 6, 7, 14, 16, 17 |
| B8 | Async paths and jobs:<br>• paths (D17): sync, direct (`OrderRequested`; the worker inserts) and outbox (`OrderCreated`; the worker pays)<br>• worker (D18), relay `polling` (D19), expiry (D20: `expires_at = commit + payment_window_ms`; status-guarded confirm; a capture on an expired order → refund)<br>• RabbitMQ row of D16 | Holds | 7–10 |
| B9 | P2b Task 22 reconciles from SQL-visible claims and deliberately exposes the risk of repairing during an outstanding Valkey-only reservation. Payment repair confirms captures, cancels declines, failures and missing payments after `settle_after_ms`, and refunds cancelled captures. | Real mode uses a quantity-aware compare-and-set, counts committed but unreleased KV cancellations as holds, and explicitly requests in-flight provider status. A later retry resumes interrupted KV compensation from Postgres. | 11 |
| B10 | Refunds (D15): `OrderFacts.refunds`; mismatch iff cancelled ∧ captures > refunds, confirmed ∧ captures − refunds = 0, or captures − refunds > 1 | Holds | 5, 14 |
| B11 | Landed P2b D15 and D20 leave an order pending after an unknown payment outcome with expiry enabled. Exact replies `pending` in that case. A captured payment that reaches an expired order is refunded. | Return `pending` for the unknown outcome. Report a captured-then-refunded checkout as `payment_failed` in real mode so the caller sees the order's final disposition. Compare Exact's guarded confirmation reply separately from the final order and refund facts. | 4 |
| B12 | `Scenario.faults: [{at_ms, target: Role, kind: {kind:"failover"}}]` (D21) | Holds | 17 |
| B13 | Metric IDs from D23 (real mode emits these exact names) | Holds | 3–11, 16 |
| B14 | Conformance file `testdata/conformance/flashsale-stores-async.json` in format A8 (the P2b file structure) | Assumed format | 18 |

**Cross-lane request PQ1 (controller: inject into P2b Task 3 and D25 before P2b Task 23 writes goldens).**

- The request: preset 08's `orders.broker` = `{"kind":"rabbitmq","prefetch":4,"delivery_limit":20,"dead_letter":true,"memory_alarm_msgs":100000}`.
- Why: §7.3 names RabbitMQ 4.4 the **queue** default (Kafka is the stream default), P6a's scope row says "the default queue", and Kafka's real mode is catalogue breadth (§12 step 8 → P9). The order queue is a work queue, which is RabbitMQ's role.
- Cost: one value in P2b's own new preset file. P2a's goldens are untouched.
- **Fallback if P2b keeps Kafka:**
  - `up --design 8` prints the box line `orders: broker kafka runs for real in P9 (named swap: set broker to rabbitmq)`.
  - The DoD tests apply the named swap (§7.7 "Queue: Kafka ↔ RabbitMQ") as a patch on `/boxes/6/broker`.

### From landed P2c (reconciled 2026-12-19)

| # | Landed contract | Real-mode follow-up | Used by |
| --- | --- | --- | --- |
| C1 | Waiting room uses `outflow_per_s`, optional `max_active`, `session_ms`, `poll_ms`, `datacenters`, `sync_ms` and `verify_at_checkout`. Lottery uses `entry_window_ms`, absolute `tokens`, `dedupe`, `token_ttl_ms`, `notify` and `verify_at_checkout`. Bot filter uses `inspect_time`, `detect_prob`, `false_positive_prob` and the tagged `deny`, `challenge` or `tarpit` action. | Start with one datacenter. Model wait and notification from the configured distributions and validate later-stage verification at checkout. | 12, 13, 20 |
| C2 | Preset 09 follows `buyers→cdn→room→lb→checkout`. Preset 10 follows `buyers/bots→filter→limiter→lottery→lb→checkout`, with a token-bucket limiter. | Tasks 20–21 also depend on real CDN and token-bucket coverage for these routes. Track the additional coverage through the edge catalogue work. | 20, 21 |
| C3 | The landed `PlannedBuyer` has arrival, send time, honest time, rank and retry draws. `traffic::bot_schedule` provides bot arrival plans. The scenario supplies bot intents, bypass behavior and buyer patience. | Task 19 assembles real plans from these sources. Pass controlled human or bot identity to the filter, and preserve distinct keys for bot intents. | 19, 20 |
| C4 | The waiting room opens at `scenario.sale.start_ms`, accrues a cumulative budget, expires sessions and abandons buyers when their patience expires. Lottery entries wait for a draw and winners wait through their notification delay. `not_selected` and `blocked` are terminal. | Keep `queued` and `entered` internal to the E10 poll protocol. Task 20 sends opening and identity data, enforces patience, and retains checkout retry behavior. | 12, 13, 20 |
| C5 | Fairness stays the P2a definition over first-arrival ranks | — | 21 |
| C6 | Use the IDs in P2c D15 and `sims/flashsale/model/src/metrics.rs`. Waiting room reports `queue_depth`, `active_sessions`, `overshoot`, `admitted_total`, `sessions_expired_total`, and `wait_ns`. Lottery outcomes are `entered\|pass\|not_selected\|token_expired`. Filter outcomes are `pass\|deny\|challenge\|tarpit`. | Emit edge-owned metrics at the gate and buyer-owned outcomes in the generator. Compare both through `TestRealMetricsMatchModel`. | 12, 13, 20 |
| C7 | The presets are `09-waiting-room` and `10-lottery`, with conformance vectors in `testdata/conformance/flashsale-edge.json`. | Keep Task 21 acceptance against the landed files. | 21 |

### From P6b (reconciled on 2026-11-30 against its plan)

- **X1. fakepay refunds and status (P6b Task 2).**
  - P6b adds `POST /v1/payments/{id}/refund` (captured → 200 `refunded`, otherwise 400 `payment_unexpected_state`), `GET /v1/payments/{id}` and `GET /v1/payments?order=N` → `{"data":[…]}`.
  - P6c uses exactly these. Task 5 implements only the subset P6c needs, with P6b's shapes, when P6b Task 2 has not landed yet. Once it has, Task 5 is skipped.
- **X2. Faults (P6b D7, Task 10).**
  - P6b adds `faults.FromScenario(scenario json.RawMessage) ([]Fault, error)` for `latency | down | pause | kill | restart`, and removes `run --faults` and `Options.Faults`.
  - Task 17 adds the `failover` case to that function. If P6b Task 10 has not landed, Task 17 creates `FromScenario` with `failover` only, and keeps `Options.Faults`.
- **X3. Wire enums (P6b Task 1).**
  - P6b appends `PaymentStatus::{Authorized, Pending, Canceled, Refunded}` and `Outcome::PaymentPending`.
  - P6c never reorders these enums. Task 14 adds P6b's four payment statuses in P6b's order if P6b Task 1 has not landed, and Task 19 appends its outcomes after every variant present.
- **X4. Shared files.** `services/internal/fakepay/*`, `schema/src/flashsale/real.rs`, `sims/flashsale/model/src/real.rs`, `cli/internal/run/run.go`, `cli/internal/faults/*` and `cli/internal/flashsale/render.go` are edited by both plans. A P6c task never runs while a P6b task edits the same package or crate.

## Execution order

| Gate | Tasks | Opens when |
| --- | --- | --- |
| **G0 — infra** | 1, 2 | P6a Task 16 is done (it edits `services/internal/svc` and `render.go`). Never beside P6a Task 17 ("nothing else runs beside it") |
| **R1 — P2b semantics** | 3–11 | G0 is done. P2b's plan is reconciled into B1–B14 (done above). The controller re-checks B7, B9, B11 and B14 when P2b Tasks 14–27 are written, and edits this plan before dispatching Tasks 4, 7 and 11. No P2b code is needed: these tasks read only this plan's contracts |
| **R2 — P2c semantics** | 12, 13 | G0 is done and P2c's plan exists. The controller reconciles C1–C7 first |
| **C1 — presets 05–08 for real** | 14 → (15) → 16 → 17 → 18 | P6a is complete (Task 17 created `cli/e2e`); P2b is complete (presets, model metrics, conformance file); Tasks 3–11 are done; P6b is not editing `run`, `faults`, `render` or `real.rs` (X4) |
| **C2 — presets 09–10 for real** | 19 → 20 → 21 | P2c is complete; Tasks 12, 13 and 18 are done |

- **Wait-free start:** G0 (Tasks 1 ∥ 2), then R1's Group 1a (Tasks 3 ∥ 5 ∥ 6) need nothing unbuilt.
- **Blocks:** none. PQ1 has a fallback.

## Parallel groups

There is one shared working tree. "Parallel" means: disjoint files, no interface dependency, and neither task's commands compile or read anything the other is editing.

- **Ruling P6c-1 (new; it relaxes P6a's "one task per Go module").** Two tasks in the same Go module may run at once if all three hold:
  1. they touch disjoint packages and no shared file (`go.mod`, `go.sum`, `images.json`, `Makefile`);
  2. every step uses package-scoped commands: `go test -race ./internal/<pkg>/...`, `golangci-lint run ./internal/<pkg>/...`, and `-tags integration` likewise;
  3. the module-wide `make go-test go-lint` runs once at the group's join, as Step 1 of the next sequential task.

  Owner directive: max parallel. Cost if wrong: a join step finds a cross-package break late.

| Group | Runs in parallel | Then |
| --- | --- | --- |
| **G0** | Task 1 (images, `services/go.mod`, `internal/testinfra`) ∥ Task 2 (migration, `internal/testpg`, `internal/svc/main.go`) | join → Group 1a |
| **1a** (R1/R2) | Task 3 (`checkout`, `stock`) ∥ Task 5 (`fakepay`) ∥ Task 6 (`vstock`, `mq`) ∥ Task 12 (`gate`, `cmd/waitingroom`; only once R2 is open) | — |
| **1b** | Task 4 (`checkout`; after 3, 5) ∥ Task 8 (`worker`, `cmd/worker`; after 3, 5, 6) ∥ Task 9 (`outbox`, `cmd/outbox-relay`; after 6) ∥ Task 10 (`expiry`, `cmd/reservation-expiry`; after 3, 6) ∥ Task 11 (`reconciler`, `cmd/reconciler`; after 3, 5, 6) ∥ Task 13 (`gate`, `cmd/lottery`, `cmd/botfilter`; after 12) | — |
| **1c** | Task 7 (`checkout`; after 4, 6) | join: `make go-test go-lint go-integration` |
| **2** (C1) | Task 14 (Rust + `cli/internal/engine`) ∥ Task 15 (`cli/internal/flashsale` render/design, `stack`, `images`) | Task 16 → 17 → 18, sequential (`run`, `faults`, `e2e` share files) |
| **3** (C2) | Task 19 (Rust + `cli/internal/engine`) | Task 20 → 21 |

**Not parallel, although the files are disjoint:**

- Tasks 3, 4 and 7 (one `checkout` package);
- Tasks 12 and 13 (one `gate` package);
- Task 14 or 19 beside any other lane's command that builds the Rust workspace or the wasm engine (P3 `make engine-assets`/`e2e`, the controller's `make ci`);
- anything beside Tasks 18 and 21 (they build the binary and run every suite);
- any P6c task beside a P6b task in the same package or crate (X4).

## File map

```
cli/internal/images/images.json                      # + valkey, rabbitmq, pgbouncer (Task 1)
cli/internal/flashsale/migrations/002_async.sql      # (Task 2)
services/go.mod, go.sum                              # + valkey-go, amqp091-go, tc modules (Task 1)
services/internal/testinfra/  testinfra.go testinfra_integration_test.go        (Task 1)
services/internal/testpg/testpg.go                   # applies every migration in order (Task 2)
services/internal/svc/  main.go main_test.go         # svc.Main (Task 2)
services/internal/stock/  restore.go restore_integration_test.go               (Task 3)
services/internal/checkout/  stock.go groupcommit.go buckets.go units.go kv.go (+ tests); config.go server.go store.go modified (Tasks 3, 4, 7)
services/internal/fakepay/  fakepay.go store.go fakepay_test.go                 (Task 5)
services/internal/vstock/  vstock.go stock.lua vstock_integration_test.go      (Task 6)
services/internal/mq/  mq.go mq_integration_test.go                             (Task 6)
services/internal/worker/  worker.go worker_test.go worker_integration_test.go (Task 8)
services/internal/outbox/  relay.go relay_integration_test.go                   (Task 9)
services/internal/expiry/  expiry.go expiry_integration_test.go                 (Task 10)
services/internal/reconciler/  reconciler.go reconciler_integration_test.go     (Task 11)
services/internal/gate/  gate.go ticket.go waitingroom.go lottery.go botfilter.go (+ tests) (Tasks 12, 13)
services/cmd/{worker,outbox-relay,reservation-expiry,reconciler,waitingroom,lottery,botfilter}/main.go
schema/src/flashsale/real.rs  sims/flashsale/model/src/real.rs  sims/flashsale/model/tests/real.rs   (Tasks 14, 19)
cli/internal/engine/types.go  testdata/real/real-run-input.json                 (Tasks 14, 19)
cli/internal/stack/service.go                        # Secrets + valkey, rabbitmq, gate_key (Task 15)
cli/internal/flashsale/  design.go render.go render_async.go render_edge.go (+ tests, goldens) (Tasks 15, 20)
cli/internal/flashsale/  stores.go valkey.go rabbit.go pgbouncer.go (+ tests)   (Tasks 16, 17)
cli/internal/run/  run.go collector.go metrics.go (+ tests)                     (Tasks 16, 20)
cli/internal/faults/  faults.go scenario.go (+ tests)                           (Task 17)
cli/internal/loadgen/  loadgen.go classify.go (+ tests)                         (Task 20)
cli/e2e/  dod_async_test.go dod_edge_test.go helpers_test.go                    (Tasks 18, 21)
Makefile, CONTRIBUTING.md, README.md                                            (Tasks 18, 21)
```

---

### Task 1: Images, Go dependencies and container test helpers

**Gate G0.** Runs in parallel with Task 2.

**Files:**
- Modify (shared, re-read first): `cli/internal/images/images.json`, `services/go.mod`, `services/go.sum`
- Create: `services/internal/testinfra/testinfra.go`, `services/internal/testinfra/testinfra_integration_test.go`

**Interfaces:**
- Consumes:
  - `cmd/pin-images`, which resolves each `tag` to `ref` (digest), `sizes` per platform and `license`;
  - `cli/internal/images/images_test.go`, which asserts that every non-dev row is digest-pinned, has an OSI licence and has both `linux/amd64` and `linux/arm64` sizes.
- Produces:

```go
// package testinfra — throwaway containers for integration tests, images read from images.json
func Ref(t *testing.T, name string) string                     // the pinned ref of images.json[name]; t.Fatal when missing
func Valkey(t *testing.T) (addr, password string)                // valkey with requirepass; stopped at test end
func RabbitMQ(t *testing.T) (amqpURL, mgmtURL string)            // rabbitmq management image, user/pass "test"
func PgBouncer(t *testing.T, appDSN, mode string, poolSize int) (dsn string) // fronts the testpg database
```

- New `images.json` rows: `valkey`, `rabbitmq` and `pgbouncer`, with the tags from the Tech Stack table and licences `BSD-3-Clause`, `MPL-2.0` and `ISC`.

- [ ] **Step 1: Write the failing tests** (`//go:build integration`):

```go
func TestValkeyStarts(t *testing.T)        // PING → PONG with the password; without it → NOAUTH error
func TestRabbitMQStarts(t *testing.T)      // declare a quorum queue with x-delivery-limit 2; publish with confirms → ack; GET mgmtURL/api/queues/%2F/<q> → messages 1
func TestPgBouncerTransactionMode(t *testing.T) // testpg.Start(t, 20); PgBouncer(t, appDSN, "transaction", 5);
    // 50 goroutines × 20 pgx queries `SELECT $1::int` (prepared statements) through it → all succeed;
    // SHOW POOLS on the admin console (db "pgbouncer", simple protocol) → sv_active+sv_idle+sv_used ≤ 5
func TestPgBouncerImageHasHealthTool(t *testing.T) // exec `pg_isready --version` in the container → exit 0 (Task 15 uses it as the healthcheck)
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/testinfra/...`. Expected: FAIL (package missing).
- [ ] **Step 3: Pin the images.** Add the three rows with `tag` and `license`, then run `cd cli && go run ./cmd/pin-images`.
  - Expected: every row has `ref` and both platform sizes.
  - If a platform is missing for an image, stop and report under "Rulings needed": the image is unusable on Apple Silicon (§7.7).
- [ ] **Step 4: Add the modules.** `cd services && go get github.com/valkey-io/valkey-go@latest github.com/rabbitmq/amqp091-go@latest github.com/testcontainers/testcontainers-go/modules/valkey@<the tc version in go.mod> github.com/testcontainers/testcontainers-go/modules/rabbitmq@<same>`.
- [ ] **Step 5: Implement `testinfra`.**
  - Reuse testpg's Docker-context logic: copy `useDockerContext`, a 10-line function, rather than export it from testpg.
  - The PgBouncer container uses `testcontainers.GenericContainer` with the E7 env.
- [ ] **Step 6:** Run `cd services && go test -race -tags integration ./internal/testinfra/... && cd ../cli && go test -race ./internal/images/...`, then `cd services && go mod tidy && golangci-lint run ./internal/testinfra/...`. Expected: PASS, lint clean, and `go.mod` keeps the four modules (all used).
- [ ] **Step 7:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Database schema for the new layouts, `testpg` migrations, `svc.Main`

**Gate G0.** Runs in parallel with Task 1.

**Files:**
- Create: `cli/internal/flashsale/migrations/002_async.sql`, `services/internal/svc/main.go`, `services/internal/svc/main_test.go`
- Modify: `services/internal/testpg/testpg.go` (it applies `migrations/*.sql` in name order instead of the one `001_init.sql` path). Read `cli/internal/flashsale/db.go` `Migrate`: if it applies only `001`, make it apply every embedded file in name order, inside the same function.

**Interfaces:**
- Produces, in `002_async.sql` (idempotent DDL; every statement uses `IF NOT EXISTS`):
  - `orders` gains `expires_at timestamptz`, `bucket integer`, `unit bigint`, `dedupe boolean NOT NULL DEFAULT false`, `cancel_reason text` (`payment_failed | expired | reconciler | restore`) and `refund_id text`;
  - `CREATE UNIQUE INDEX orders_dedupe_key ON orders (key) WHERE dedupe` (E13);
  - `CREATE INDEX orders_pending_expiry ON orders (expires_at) WHERE status = 'pending' AND expires_at IS NOT NULL`;
  - `units (sku text, id bigint, status text NOT NULL CHECK (status IN ('free','reserved','sold')), order_id bigint, PRIMARY KEY (sku, id))` plus `CREATE INDEX units_free ON units (sku, id) WHERE status = 'free'`;
  - `stock_buckets (sku text, bucket integer, stock bigint NOT NULL, PRIMARY KEY (sku, bucket))`;
  - `outbox (id bigserial PRIMARY KEY, order_id bigint NOT NULL, payload jsonb NOT NULL, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), sent_at timestamptz)` plus `CREATE INDEX outbox_unsent ON outbox (id) WHERE sent_at IS NULL`;
  - grants `SELECT, INSERT, UPDATE, DELETE` on the three new tables and `USAGE, SELECT` on `outbox_id_seq` to `failcraft_app`.
- Produces, in `svc`:

```go
// Build makes a service from its FAILCRAFT_CONFIG bytes; stop runs after the server has shut down.
type Build func(ctx context.Context, cfg []byte, getenv func(string) string) (h http.Handler, stop func(), err error)
// Run: args[1] == "health" → probe http://127.0.0.1:$PORT/readyz (svc.Healthcheck) and return its result as an error;
// otherwise validate PORT (default 8080), SetupOTel(ctx, name), build, Serve until ctx ends, then stop().
func Run(ctx context.Context, name string, args []string, getenv func(string) string, build Build) error
func Main(name string, build Build) // signal.NotifyContext(SIGINT, SIGTERM) + Run + "name: err" on stderr + exit 1
```

- [ ] **Step 1: Write the failing tests:**

```go
// services/internal/svc/main_test.go
func TestRunServesUntilCancel(t *testing.T)  // PORT = a free port; build returns a mux with GET /x → 204; GET /x → 204; cancel → Run returns nil and stop was called once
func TestRunRejectsBadPort(t *testing.T)     // PORT "0", "70000", "abc" → error naming PORT; build never called
func TestRunPropagatesBuildError(t *testing.T) // build error "bad config" → Run returns it wrapped with the service name
// services/internal/testpg — exercised by every existing integration test, plus:
func TestMigrationsCreateAsyncTables(t *testing.T) // //go:build integration; testpg.Start → tables units, stock_buckets, outbox exist;
    // inserting two dedupe=true orders with key "k" → second fails 23505; two dedupe=false with key "k" → both succeed
```

- [ ] **Step 2:** Run `cd services && go test -race ./internal/svc/... && go test -race -tags integration ./internal/testpg/...`. Expected: FAIL.
- [ ] **Step 3:** Write the migration and `svc/main.go`, and change `testpg` to glob `../../../cli/internal/flashsale/migrations/*.sql`, sorted.
- [ ] **Step 4:** Run the Step 2 commands plus `cd cli && go test -race ./internal/flashsale/...` and `golangci-lint run ./internal/svc/... ./internal/testpg/...` (in `services`). Expected: PASS. The landed checkout integration tests still pass: `cd services && go test -race -tags integration ./internal/checkout/...`.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Checkout `Stock` interface, group commit and bucketed stock

**Gate R1, Group 1a.** Step 1 is the G0 join.

**Files:**
- Create: `services/internal/checkout/stock.go`, `groupcommit.go`, `buckets.go`, `groupcommit_integration_test.go`, `buckets_integration_test.go`, `services/internal/stock/restore.go`, `services/internal/stock/restore_integration_test.go`
- Modify: `services/internal/checkout/store.go` (`Confirm` returns `(bool, error)`), `server.go` (holds a `Stock`, not `*Store`), `config.go` (validates the new strategy kinds), `strategy.go` (`ParseStrategy` accepts `group_commit`, `bucketed`, `row_per_unit`, `lua_reservation`)

**Interfaces:**
- Produces:

```go
// checkout/stock.go — one stock-store strategy's purchase and compensation programs
type Stock interface {
    Reserve(ctx context.Context, a Attempt) Result // one purchase; never a Go error (outcome error + code)
    Confirm(ctx context.Context, order uint64, paymentID string) (confirmed bool, err error) // false: the order left pending (expired)
    Cancel(ctx context.Context, order uint64, reason string) error // cancel + restore in one txn; no-op when not pending
}
func NewStock(cfg Config, pool *pgxpool.Pool, deps StockDeps) (Stock, error) // picks *Store, *GroupCommit, *Buckets, *Units (Task 4), *KV (Task 7)
type StockDeps struct {
    AppTime   func(ctx context.Context) error
    OnAcquire func(time.Duration)
    Observe   func(id string, ns int64)
    Inc       func(id string, n uint64)
    Rand      func() uint64      // the replica's PCG, under the server's lock
    StoreBox  string             // the metric box label for batch_size
}
type Strategy struct { Kind string; MaxRetries, MaxBatch, MaxWaitUS, Buckets, Probes uint32; OnEmpty string } // fields per kind
// stock/restore.go — the SQL restore of one order, shared by checkout, expiry, worker and reconciler
func RestoreTx(ctx context.Context, tx pgx.Tx, strategyKind string, order uint64) error
    // group_commit, conditional_update, naive_rmw, select_for_update, optimistic: skus.stock += qty (no app time: jobs have none)
    // bucketed: stock_buckets[order.bucket] += qty; row_per_unit: units of order → free, order_id NULL
```

- **Group commit (B4, E8),** per `(replica, sku)`:
  - A member first runs the naive count (`per_user_limit_check = naive`) in its own transaction, then one `AppTime`, then enqueues.
  - The writer goroutine opens a window of `max_wait_us` at the first member and closes it early at `max_batch`.
  - In one transaction at the configured isolation:
    1. `SELECT stock FROM skus WHERE id=$1 FOR UPDATE`;
    2. for `unique_constraint`: the member buyers who already hold a live order, plus in-batch duplicates after the first, get `limit_exceeded` with code `unique_violation`;
    3. the next `n = min(stock, eligible)` members get orders: one `UPDATE skus SET stock = stock - n` and one multi-row `INSERT … RETURNING id` with `read_stock` = the locked value and `wrote_stock` = value − n;
    4. the rest get `sold_out`.
  - Then commit, and `Observe("batch_size{box=<store>}", batchLen)`.
  - A batch error gives every member `error` with the error's code, and the server's retry policy re-runs each member.
- **Bucketed (B6):**
  - The start bucket is `Rand() % buckets`.
  - Each probe is its own statement inside the purchase transaction: `UPDATE stock_buckets SET stock = stock - $q WHERE sku=$1 AND bucket=$2 AND stock >= $q RETURNING stock`.
  - The order row stores `bucket`. All probes empty → `sold_out`. `AppTime` runs once, before the first probe.

- [ ] **Step 1: Join check.** Run `make go-test go-lint`. Expected: PASS (G0 joined clean).
- [ ] **Step 2: Write the failing tests** (`//go:build integration` unless noted; the store comes from `testpg.Start(t, 100)`):

```go
func TestStrategyParsesNewKinds(t *testing.T) // unit: group_commit{max_batch 32,max_wait_us 500} ok; bucketed{buckets 8,probes 9} → "probes must be ≤ buckets"; kv_decr → "strategy kv_decr runs for real in a later phase"
func TestGroupCommitBatchesAndNeverOversells(t *testing.T) // stock 50; 200 concurrent Reserve on one replica, max_batch 32, max_wait_us 2000
    // → exactly 50 ok + 150 sold_out; Σ observed batch_size == 200; count of batches < 200; skus.stock == 0; 50 order rows
func TestGroupCommitJudgesUniqueViolatorsFirst(t *testing.T) // unique_constraint, stock 2; one batch [buyer 1, buyer 1, buyer 2, buyer 3]
    // → outcomes [ok, limit_exceeded/unique_violation, ok, sold_out]
func TestGroupCommitWindowCloses(t *testing.T) // a single member with max_wait_us 1000 returns within 50 ms (window closes without filling)
func TestBucketedSplitsAndFalseSoldOut(t *testing.T) // stock 10, buckets 4 → rows [3,3,2,2]; drain bucket 0 directly;
    // Reserve with Rand fixed to 0, probes 1 → sold_out while Σ stock 7 > 0; probes 2 → ok from bucket 1 (order.bucket == 1)
func TestRestoreTx(t *testing.T) // per kind: conditional (+1 on skus), bucketed (+1 on the order's bucket only), row_per_unit (its unit free, order_id NULL)
func TestConfirmReportsExpired(t *testing.T) // landed *Store: Confirm on a cancelled order → (false, nil); on pending → (true, nil)
```

- [ ] **Step 3:** Run `cd services && go test -race -tags integration ./internal/checkout/... ./internal/stock/...`. Expected: FAIL.
- [ ] **Step 4:** Implement. `Server.execute` keeps its P6a flow through the `Stock` interface. Every landed checkout test keeps passing unchanged, apart from the `Confirm` signature.
- [ ] **Step 5:** Run the Step 3 command, `go test -race ./internal/checkout/... ./internal/stock/...` and `golangci-lint run ./internal/checkout/... ./internal/stock/...` (in `services`). Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Row-per-unit stock, expiry stamps and the late-capture refund

**Gate R1, Group 1b** (after Tasks 3 and 5). Before dispatch, the controller re-checks B11 against P2b Tasks 16 and 21.

**Files:**
- Create: `services/internal/checkout/units.go`, `units_integration_test.go`
- Modify: `services/internal/checkout/server.go` (the expiry branch of `execute`, the refund call, the reset body), `config.go` (`Orders.Expiry bool`), `payment.go` (`refund`)

**Interfaces:**
- Consumes: `Stock` and `RestoreTx` (Task 3); fakepay `POST /v1/payments/{id}/refund` (Task 5 or P6b Task 2, X1).
- Produces:
  - `*Units` implements `Stock`, with the program of B5. The claim is `SELECT id FROM units WHERE sku=$1 AND status='free' ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED`.
  - `on_empty: wait_locked`: when the claim finds no row, run the same query without `SKIP LOCKED`. No free unit at all → `sold_out`. A row returned after the wait → claimed. Under READ COMMITTED, Postgres re-checks the `WHERE` after the wait, so a unit taken meanwhile yields no row and the loop re-runs the skip-locked claim.
  - `MarkReserved` sets the unit to `reserved` with `order_id`, and the order row stores `unit`.
  - `Confirm` marks the unit `sold`; `Cancel` frees it through `RestoreTx`.
  - Config: `Orders *OrderLink { BoxID string; Outbox, Expiry bool }` (`Expiry` is true when a `reservation_expiry` box's `order_store` link reaches this store).
  - The reset body becomes `{"seed": "<hex>", "payment_window_ms": <u64>}`, decoded strictly (`payment_window_ms` is optional, default 0).
  - With `Expiry` set, every purchase stamps `expires_at = clock_timestamp() + payment_window_ms`.
  - `execute` with `Expiry` set (B8, B11):
    - payment timeout with an unknown outcome → leave the order pending, reply `pending`;
    - captured, but `Confirm` returns false → `refund` (`POST /v1/payments/{payment id}/refund`), then `UPDATE orders SET refund_id = <payment id>`, reply `payment_failed`;
    - declined → `Cancel(order, "payment_failed")`.

- [ ] **Step 1: Write the failing tests** (integration; fakepay in-process with `httptest` and `fakepay.New(cfg).Handler()`):

```go
func TestUnitsClaimLowestFreeWithoutWaiting(t *testing.T) // stock 3; hold unit 0's row lock in another txn; Reserve → ok on unit 1 within 50 ms
func TestUnitsOnEmptySoldOutVsWaitLocked(t *testing.T) // stock 1, unit 0 locked by an open txn that later rolls back:
    // on_empty sold_out → sold_out at once; wait_locked → blocks, then ok on unit 0 after the rollback
func TestUnitsNeverOversellUnderLoad(t *testing.T) // stock 100, 400 concurrent buyers → 100 ok, 300 sold_out, units sold+reserved == 100
func TestExpiryStampAndTimeoutLeavesPending(t *testing.T) // Expiry true, reset payment_window_ms 60000, fakepay latency 3 s, payment timeout 100 ms
    // → reply pending; order pending with expires_at ≈ created_at + 60 s (±1 s); unit still reserved
func TestConfirmAfterExpiryRefunds(t *testing.T) // capture succeeds but the order was cancelled meanwhile (cancel it from the test inside the fake's handler)
    // → reply payment_failed; fakepay snapshot status refunded for order-<id>; order cancelled with refund_id set; unit free
func TestResetBodyRejectsUnknownField(t *testing.T) // unit: {"seed":"…","bogus":1} → 400
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/checkout/... -run 'Units|Expiry|Refund|Reset'`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race ./internal/checkout/... && go test -race -tags integration ./internal/checkout/... && golangci-lint run ./internal/checkout/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: fakepay refunds and status queries

**Gate R1, Group 1a.** Check X1 first. If P6b Task 2 has landed, skip this task and record that in the report: Tasks 4, 8 and 11 then call P6b's endpoints, which have the same shapes.

**Files:**
- Modify (X4: never beside a P6b fakepay task): `services/internal/fakepay/fakepay.go`, `store.go`, `fakepay_test.go`

**Interfaces** (exactly P6b Task 2's shapes, so whichever plan lands first, callers see one API):
- `POST /v1/payments/{id}/refund`:
  - `captured` → `200 {id, status:"refunded", order, amount}`;
  - a second call → `400 {"error":{"type":"invalid_request_error","code":"payment_unexpected_state"}}`;
  - unknown id → `404 resource_missing`.
- `GET /v1/payments/{id}` → `200` with the payment object, whose `status` is one of `captured | declined | failed | refunded`; an in-flight payment → `404 resource_missing`.
- `GET /v1/payments?order=N` → `200 {"data":[payment…]}`, in creation order.
- `GET /admin/snapshot` lists a refunded payment with `status: "refunded"`.
- No conformance cases are added here: P6b owns the refund vectors (its Task 2).

- [ ] **Step 1: Write the failing tests:**

```go
func TestRefundLifecycle(t *testing.T) // capture order 1 → POST /v1/payments/pay_1/refund → 200 refunded; GET /v1/payments/pay_1 → refunded; snapshot status refunded
func TestRefundErrors(t *testing.T)    // declined payment → 400 payment_unexpected_state; refund twice → 400 on the second; unknown id → 404
func TestPaymentsByOrder(t *testing.T) // two payments for order 7 (key reuse is a 400, so use two keys) → data in creation order; order 8 → empty data
```

- [ ] **Step 2:** Run `cd services && go test -race ./internal/fakepay/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race ./internal/fakepay/... && golangci-lint run ./internal/fakepay/...`. Expected: PASS, and the existing conformance replay is unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Valkey stock and RabbitMQ client libraries

**Gate R1, Group 1a.**

**Files:**
- Create: `services/internal/vstock/vstock.go`, `stock.lua` (embedded), `vstock_integration_test.go`, `services/internal/mq/mq.go`, `mq_test.go`, `mq_integration_test.go`

**Interfaces:**
- Produces:

```go
// package vstock — the kv stock store; keys stock:{sku}; one Lua script file, three functions selected by ARGV[1]
type Client struct{ /* valkey-go client */ }
func New(addr, password string) (*Client, error)
func (c *Client) Reserve(ctx context.Context, sku string, qty int64) (bool, error) // B7: atomic check-and-decrement
func (c *Client) Release(ctx context.Context, sku string, qty int64) error          // INCRBY
func (c *Client) Get(ctx context.Context, sku string) (int64, error)
func (c *Client) CompareAndSet(ctx context.Context, sku string, old, new int64) (bool, error) // reconciler repair
func (c *Client) Inflight() int64 // commands sent and not yet answered: the queue_depth{box=<kv>} gauge (a client-side measure)
func (c *Client) Close()
// package mq — RabbitMQ (E6)
type Broker struct{ Prefetch, DeliveryLimit, MemoryAlarmMsgs uint32; DeadLetter bool }
func ParseBroker(raw json.RawMessage) (Broker, error) // kind must be "rabbitmq", else "broker <kind> runs for real in P9"
type Message struct { Type string `json:"type"` /* order_requested | order_created */; Order uint64 `json:"order,omitempty"`; Key string `json:"key"`;
    Buyer uint32 `json:"buyer"`; SKU string `json:"sku"`; Qty uint32 `json:"qty"`; Req uint64 `json:"req"`; Attempt uint32 `json:"attempt"` }
type Delivery struct { Message; Count int64 /* x-delivery-count, 0 on first */; Redelivered bool }
type Ack int
const ( AckOK Ack = iota; NackRequeue; NackDrop )
var ErrRejected = errors.New("broker rejected the message") // a publisher nack (x-max-length reject-publish)
func Dial(url string) (*Conn, error)
func (c *Conn) Declare(queue string, b Broker) error // quorum queue + DLQ per E6; idempotent
func (c *Conn) Publish(ctx context.Context, queue string, m Message) error // persistent, waits for the confirm
func (c *Conn) Consume(ctx context.Context, queue string, prefetch int, h func(context.Context, Delivery) Ack) error // returns when ctx ends or the channel closes
func (c *Conn) Purge(queue string) (int, error) // queue and its DLQ
func (c *Conn) Close() error
```

- [ ] **Step 1: Write the failing tests** (`*_integration_test.go` use `testinfra.Valkey`/`RabbitMQ`):

```go
func TestReserveIsAtomic(t *testing.T)   // SET stock:s 100; 500 concurrent Reserve(1) → exactly 100 true; Get → 0
func TestReleaseAndCAS(t *testing.T)      // Release(3) → 3; CAS(3→7) true, CAS(3→9) false; Get → 7
func TestInflightCounts(t *testing.T)     // while 50 Reserve calls block on CLIENT PAUSE 200 ms, Inflight() ≥ 1; afterwards 0
func TestParseBroker(t *testing.T)        // unit: rabbitmq row of P2b Task 1 → Broker; kafka → error "broker kafka runs for real in P9"
func TestPublishConsumeAck(t *testing.T)  // publish 10, consume prefetch 4 with AckOK → 10 handled once, queue empty
func TestDeliveryLimitDeadLetters(t *testing.T) // delivery_limit 2, dead_letter true; always NackRequeue → after 2 deliveries the message is in "<q>.dlq"
func TestMaxLengthRejectsPublish(t *testing.T)  // memory_alarm_msgs 3, no consumer → 4th Publish returns ErrRejected
func TestCloseRequeuesUnacked(t *testing.T)     // consume without acking, Close the channel → the message is redelivered with Redelivered true and Count 1
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/vstock/... ./internal/mq/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the Step 2 command, `go test -race ./internal/mq/...` and `golangci-lint run ./internal/vstock/... ./internal/mq/...` (in `services`). Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Checkout with a Valkey stock store, a separate order store, the outbox row and the direct queue path

**Gate R1, Group 1c** (after Tasks 4 and 6). Before dispatch, the controller re-checks B7 against P2b Task 23.

**Files:**
- Create: `services/internal/checkout/kv.go`, `kv_integration_test.go`
- Modify: `services/internal/checkout/config.go`, `server.go`, `services/cmd/checkout/main.go` (reads `FAILCRAFT_VALKEY`, `FAILCRAFT_VALKEY_PASSWORD`, `FAILCRAFT_AMQP`)

**Interfaces:**
- Consumes: `vstock.Client`, `mq.Conn`, `mq.ParseBroker` (Task 6); `Stock`, `RestoreTx` (Task 3); `OrderLink` (Task 4).
- Produces, in `config.go`:
  - `Store.Kind` (`"postgres"` | `"cache_kv"`);
  - `Queue *QueueLink { BoxID, Name string; Broker json.RawMessage }` (direct path: the checkout has a `queue_producer` link);
  - `Orders.Outbox` (the outbox path: a relay's `outbox_source` reaches the order store).
- `*KV` implements `Stock`:
  - `Reserve`:
    1. the naive count, if configured, on the order store;
    2. `AppTime`;
    3. `vstock.Reserve`, then `Inc("requests_total{box=<kv>,outcome=reserved|sold_out}")`;
    4. **sync or outbox:** one order-store transaction (`InsertOrder` + an outbox row `{"type":"order_created","order":id,…}` when `Outbox`). On failure after the retry policy, `Release` (retried without cap through `land`) and reply `error`. **Direct:** `Publish(order_requested)`. On `ErrRejected` or an error after the retries, `Release` and reply `error`.
  - `Confirm` and `Cancel` work on the order store. `Cancel` restores with `vstock.Release` after its commit, retried without cap.
- `execute`: on the outbox or direct path, reply `ok` right after `Reserve` (P2b D17: payment pending), with no payment call.
- The gauge `queue_depth{box=<kv>}` = `Inflight()`, set at every drain.

- [ ] **Step 1: Write the failing tests** (integration; testpg + `testinfra.Valkey` + `testinfra.RabbitMQ`):

```go
func TestKVSyncPathConfirms(t *testing.T) // stock 5 in Valkey; 20 buyers with fakepay → 5 confirmed orders (pg), 15 sold_out; Valkey 0; counters reserved 5, sold_out 15
func TestKVOrderStoreFailureReleases(t *testing.T) // order store unreachable (pool on a closed port) → reply error; Valkey back to the initial stock
func TestKVOutboxPathWritesOutboxRow(t *testing.T) // Orders.Outbox true → reply ok with an order id; order pending; one outbox row whose payload type is order_created and order == id; no fakepay call
func TestKVDirectPathPublishes(t *testing.T) // Queue set → reply ok without an order id; one order_requested message with the attempt's key, buyer, req and attempt; no order row
func TestKVDirectPublishRejectedReleases(t *testing.T) // max length 0 → reply error; Valkey stock restored
func TestKVCancelRestoresAfterCommit(t *testing.T) // pending order → Cancel → order cancelled, Valkey +1
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/checkout/... -run KV`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4: Join.** Run `make go-test go-lint go-integration`. Expected: PASS. Groups 1a–1c are joined, apart from Task 13 when R2 opened late.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Worker service

**Gate R1, Group 1b** (after Tasks 3, 5 and 6).

**Files:**
- Create: `services/internal/worker/worker.go`, `worker_test.go`, `worker_integration_test.go`, `services/cmd/worker/main.go`

**Interfaces:**
- Consumes: `mq` and `vstock` (Task 6), `stock.RestoreTx` (Task 3), fakepay refunds (Task 5), `svc.Main` and `svc.MountAdmin` (Task 2).
- Produces:

```go
type Config struct {
    BoxID   string          `json:"box_id"`
    Replica uint32          `json:"replica"`
    Worker  json.RawMessage `json:"worker"`     // the P2b WorkerConfig minus id/kind (B1)
    Queue   QueueLink       `json:"queue"`      // {box_id, name, broker}
    Orders  StoreLink       `json:"orders"`     // {box_id, strategy kind of the stock store when SQL}
    Stock   *StockLink      `json:"stock"`      // {box_id, kind: postgres|cache_kv, strategy}; nil without a stock_store link
    Payment *PaymentLink    `json:"payment"`    // {box_id, timeout_ms}; nil without a payment link
}
func New(ctx context.Context, cfg Config, getenv func(string) string) (*Worker, error) // env: FAILCRAFT_DSN, FAILCRAFT_AMQP, FAILCRAFT_VALKEY(_PASSWORD), FAILCRAFT_PAY_URL
func (w *Worker) Handler() http.Handler // /admin/reset, /admin/start, GET /admin/state, drain, health
func (w *Worker) Pending() int          // ready (passive declare) + unacked in flight
```

- **Job flow** (P2b D18; `concurrency` consumers per replica, prefetch = broker `prefetch`):
  1. sleep one `process_time` sample;
  2. `order_requested` only: insert the order (E13: `dedupe = idempotent`, `ON CONFLICT (key) WHERE dedupe DO NOTHING`; a skipped insert counts `outcome=duplicate`);
  3. with a payment link, `order_created` or a just-inserted order: pay with key `order-<id>`; captured → status-guarded confirm (false → refund, B8); declined → cancel (`cancel_reason payment_failed`) and restore (`RestoreTx`, or `vstock.Release` after the commit);
  4. ack.
- **Poison** (E14) nacks with requeue at step 1; the broker's delivery limit then dead-letters it. Count `outcome=poison` once per message, on its first delivery.
- **Crash** (E14) happens before step k ∈ {1,2,3,4}.
- **Metrics (B13):** `requests_total{box=<worker>,outcome=ok|failed|duplicate|poison}`, `crashes_total{box}`, `latency_ns{box=<worker>}` (delivery → ack).
- **Reset** (E9): cancel the consumers, wait for in-flight jobs to finish or abandon them (≤ 2 s), `Purge`, zero the metrics, reseed `PCG(seed, replica)`, stay paused until `/admin/start`.

- [ ] **Step 1: Write the failing tests** (integration unless noted):

```go
func TestConfigRejectsUnknownFields(t *testing.T) // unit: worker JSON with "bogus" → error naming bogus
func TestOutboxMessagePaysAndConfirms(t *testing.T) // pending order 1 + order_created → captured → confirmed with payment_id; ok counter 1
func TestDeclineCancelsAndRestoresKV(t *testing.T) // fail_prob 1, kv stock store → order cancelled payment_failed; Valkey +1
func TestConfirmOnExpiredOrderRefunds(t *testing.T) // order already cancelled expired → capture → refund_id set; fakepay status refunded
func TestCrashAfterCommitDuplicatesOnlyWithoutIdempotency(t *testing.T) // order_requested ×50, crash forced before step 4 on every first delivery:
    // idempotent false → order rows with duplicate keys > 0; idempotent true → exactly 50 orders, duplicate counter > 0
func TestPoisonDeadLetters(t *testing.T) // poison_prob 1, delivery_limit 3, dead_letter → message in DLQ; poison counter 1; no order
func TestResetPausesAndPurges(t *testing.T) // 100 queued messages; /admin/reset → queue and DLQ empty, Pending 0, no job runs until /admin/start;
    // a message published after reset and before start is consumed only after start
func TestStateReportsPending(t *testing.T) // 10 ready, consumer paused → {"pending":10}
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/worker/...`. Expected: FAIL.
- [ ] **Step 3:** Implement, with `cmd/worker/main.go` = `svc.Main("worker", build)`.
- [ ] **Step 4:** Run `cd services && go test -race ./internal/worker/... && go test -race -tags integration ./internal/worker/... && golangci-lint run ./internal/worker/... ./cmd/worker/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Outbox relay service (polling)

**Gate R1, Group 1b** (after Task 6).

**Files:**
- Create: `services/internal/outbox/relay.go`, `relay_integration_test.go`, `services/cmd/outbox-relay/main.go`

**Interfaces:**
- Produces: `type Config { BoxID; Relay json.RawMessage /* P2b OutboxRelayConfig minus id/kind */; Source StoreLink; Queue QueueLink }`, plus `New`, `Handler` and `Pending` as for the worker.
  - `mode.kind` other than `polling` → error `"outbox_relay mode cdc runs for real in P9 (Debezium)"`.
- **Each tick,** every `interval_ms` (P2b D19), runs one transaction:
  1. `SELECT id, payload FROM outbox WHERE sent_at IS NULL ORDER BY id LIMIT $batch FOR UPDATE SKIP LOCKED`;
  2. publish each row in order (confirms);
  3. `UPDATE outbox SET sent_at = clock_timestamp() WHERE id = ANY($1)`;
  4. commit.
- **A publish error** rolls back; the next tick retries.
- **Crash** (E14): with `crash_prob` per batch, roll back **after** publishing (the rows stay unsent), then sleep `restart_ms`.
- **Metrics:** `published_total{box=<relay>}`. The gauge `outbox_pending{box}` comes from the CLI's DB poll (Task 16), not from here.

- [ ] **Step 1: Write the failing tests:**

```go
func TestRelayPublishesInOrderAndMarks(t *testing.T) // 25 outbox rows, batch 10, interval 50 ms → 25 messages in id order; all sent_at set; published_total 25
func TestRelayCrashRepublishes(t *testing.T) // crash_prob 1 for the first tick only (test hook on the PCG), restart_ms 100 → rows 1–10 published twice; then marked once
func TestRelayResetPauses(t *testing.T) // /admin/reset → no publish until /admin/start; Pending == count of unsent rows
func TestRelayRejectsCDC(t *testing.T)  // mode cdc → New error "outbox_relay mode cdc runs for real in P9 (Debezium)"
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/outbox/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race -tags integration ./internal/outbox/... && golangci-lint run ./internal/outbox/... ./cmd/outbox-relay/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Reservation expiry service

**Gate R1, Group 1b** (after Tasks 3 and 6).

**Files:**
- Create: `services/internal/expiry/expiry.go`, `expiry_integration_test.go`, `services/cmd/reservation-expiry/main.go`

**Interfaces:**
- Produces: `type Config { BoxID; Expiry json.RawMessage /* {interval_ms, batch} */; Orders StoreLink; Stock StockLink }`, `New`, `Handler`; `Pending()` is always 0.
- **Each tick,** every `interval_ms` (P2b D20), runs one transaction:
  1. `SELECT id FROM orders WHERE status='pending' AND expires_at <= clock_timestamp() ORDER BY id LIMIT $batch FOR UPDATE SKIP LOCKED`;
  2. per order: `UPDATE orders SET status='cancelled', cancelled_at=clock_timestamp(), cancel_reason='expired' WHERE id=$1 AND status='pending'` plus `stock.RestoreTx` for SQL stock;
  3. commit;
  4. then `vstock.Release` per order for kv stock, retried without cap.
- **Metric:** `expired_total{box}`.

- [ ] **Step 1: Write the failing tests:**

```go
func TestExpiresOnlyDueOrders(t *testing.T) // row_per_unit; 3 pending orders, expires_at past/past/future; batch 1, interval 50 ms
    // → after 200 ms two cancelled (expired), units free; the future one untouched; expired_total 2
func TestExpiryRestoresKV(t *testing.T) // kv stock; one due order → Valkey +1 after the commit
func TestExpiryRacesConfirm(t *testing.T) // 200 iterations: one due order; run Units.Confirm and one expiry tick concurrently
    // → each iteration ends exactly one of {confirmed + unit sold, cancelled + unit free}; never confirmed with unit free
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/expiry/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race -tags integration ./internal/expiry/... && golangci-lint run ./internal/expiry/... ./cmd/reservation-expiry/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Reconciler service

**Gate R1, Group 1b** (after Tasks 3, 5 and 6). Before dispatch, the controller replaces B9 with P2b Task 22's rules if they differ.

**Files:**
- Create: `services/internal/reconciler/reconciler.go`, `reconciler_integration_test.go`, `services/cmd/reconciler/main.go`

**Interfaces:**
- Produces: `type Config { BoxID; Reconciler json.RawMessage /* B1 */; Orders StoreLink; Stock *StockLink; Payment *PaymentLink }`, `New`, `Handler`; `Pending()` is always 0.
- **Each tick,** every `interval_ms`, per B9:
  - **`repair_stock`:** for each SKU, `truth = skus.stock_initial − count(orders WHERE sku AND status IN ('pending','confirmed'))`. When `Get ≠ truth`: `CompareAndSet(old, truth)`, and `reconciled_total{box,kind="stock"}` += 1.
  - **`repair_payments`:**
    - pending orders with `created_at ≤ now − settle_after_ms`: `GET /v1/payments?order=<id>` (the newest payment counts; none → treated as unknown). Captured → confirm (`kind="confirm"`). Declined, failed or 404 → cancel `reconciler` + restore (`kind="cancel"`). In flight → skip.
    - cancelled orders with `refund_id IS NULL` whose payment status is captured → refund, then set `refund_id` (`kind="refund"`).
- **Concurrency:** one tick at a time per reconciler.

- [ ] **Step 1: Write the failing tests:**

```go
func TestRepairsKVDrift(t *testing.T) // initial 10, 3 pending + 2 confirmed orders, Valkey 9 (drifted) → after one tick Valkey 5; reconciled stock 1
func TestNoRepairWhenInSync(t *testing.T) // Valkey == truth → no write, counter 0
func TestRepairsPayments(t *testing.T) // settle_after 0; pending order A captured at fakepay, B declined, C unknown key; cancelled D captured
    // → A confirmed, B and C cancelled (reconciler) with stock restored, D refunded; counters confirm 1, cancel 2, refund 1
func TestRespectsSettleAfter(t *testing.T) // settle_after 60000 → a fresh pending order untouched
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/reconciler/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race -tags integration ./internal/reconciler/... && golangci-lint run ./internal/reconciler/... ./cmd/reconciler/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Gate core and the waiting room

**Gate R2, Group 1a.** Uses the reconciled C1, C4 and C6 above.

**Files:**
- Create: `services/internal/gate/gate.go`, `ticket.go`, `waitingroom.go`, `gate_test.go`, `ticket_test.go`, `waitingroom_test.go`, `services/cmd/waitingroom/main.go`

**Interfaces:**
- Produces:

```go
// ticket.go — fc_gate cookie value = base64url(payload) + "." + base64url(HMAC-SHA256(key, payload))
type Ticket struct { Box string; Buyer uint32; Seq uint64; FirstNs int64; Admitted bool; ExpNs int64; Run string } // ns since gate start
func Sign(key []byte, t Ticket) string
func Verify(key []byte, s string, box string, buyer uint32, nowNs int64) (Ticket, error) // bad MAC, other box, other buyer, expired → error
// gate.go
type Decision struct { Pass bool; Status int; Body any; Ticket *Ticket } // Pass → proxy upstream
type Policy interface { Advance(nowNs int64); Decide(buyer uint32, t *Ticket, nowNs int64) Decision; Done(buyer uint32, t *Ticket, outcome string); Reset(seed uint64, stock int64, openNs int64) }
type Config struct { BoxID string; Kind string; Policy json.RawMessage; Upstream string } // Upstream = the http downstream base URL
func New(cfg Config, key []byte, p Policy, metrics *svc.Metrics) (*Gate, error) // reads the buyer from the JSON body (buffered, ≤ 4 KiB, restored for proxying)
func (g *Gate) Handler() http.Handler // POST /checkout → Decide; Pass → httputil.ReverseProxy under context.WithoutCancel (P6a-11), gate cookie stripped; /admin/reset {seed, stock, open_ms}, /admin/start, drain, health
```

- **Waiting room** (C1, C4; E3: one replica, in memory):
  - **Admission budget.** Accrue `outflow_per_s` slots from the configured opening time and cap admitted sessions at `max_active` when present. A session ends on a terminal checkout outcome (`ok | sold_out | limit_exceeded | payment_failed`) or after `session_ms`.
  - **`fifo`:** the first visit gets `Seq` from a counter. Admit a poll only when its `Seq` is the lowest among live waiters (waiters expire after `2 × poll_ms` without a poll) and budget is free.
  - **`fair_timestamp`.** An identity's first visit assigns its sequence. Its signed poll can admit when its sequence is below the cumulative budget and capacity is available.
  - **`random`:** any poll is admitted when budget is free. Unfairness comes from poll timing, as at Shopify.
  - **`shuffled_prequeue`.** Shuffle waiting visits once at the sale opening, then append later arrivals in FIFO order.
  - **Responses:** not admitted → E10 `queued` with `poll_after_ms = poll_ms` and a refreshed ticket. An admitted ticket passes until it expires.
- **Metrics (C6).** Report admission, expiry, queue depth, active sessions, overshoot, and the hold duration. The generator counts buyer-side outcomes.
- **Reset** clears all state, invalidates prior-run tickets, reseeds, and waits for `/admin/start` (E11). Requests before start get `503`.

- [ ] **Step 1: Write the failing tests** (unit, `httptest`, upstream is a fake recording requests):

```go
func TestTicketForgeryAndReplay(t *testing.T) // tampered payload, wrong key, other buyer's cookie, other box, expired → each refused (queued again, never proxied)
func TestFifoAdmitsInArrivalOrder(t *testing.T) // outflow_per_s 1000, max_active 1; buyers 1..5 visit in order, all poll every 10 ms;
    // the upstream sees buyers in order 1,2,3,4,5 (each completes before the next)
func TestRandomAdmitsByPollTiming(t *testing.T) // max_active 1; buyer 5 polls right after a slot frees, buyer 1 later → buyer 5 admitted first
func TestFairTimestampOrdersByFirstVisit(t *testing.T) // the later visitor cannot claim the first accrued slot
func TestShuffledPrequeueIsSeeded(t *testing.T) // 20 pre-queue visitors, seed s → same admission order twice; another seed → a different order
func TestBudgetAndSessionTTL(t *testing.T) // max_active 2: a third admitted only after one session ends or session_ttl passes
func TestProxyKeepsWorkOnClientAbort(t *testing.T) // client cancels mid-request → the upstream request completes (its ctx not cancelled)
func TestNotStartedReturns503(t *testing.T)
```

- [ ] **Step 2:** Run `cd services && go test -race ./internal/gate/...`. Expected: FAIL.
- [ ] **Step 3:** Implement, with `cmd/waitingroom/main.go` = `svc.Main("waitingroom", …)` (key from `FAILCRAFT_GATE_KEY`, hex, 32 bytes).
- [ ] **Step 4:** Run `cd services && go test -race ./internal/gate/... && golangci-lint run ./internal/gate/... ./cmd/waitingroom/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Lottery and bot filter gates

**Gate R2, Group 1b** (after Task 12).

**Files:**
- Create: `services/internal/gate/lottery.go`, `botfilter.go`, `lottery_test.go`, `botfilter_test.go`, `services/cmd/lottery/main.go`, `services/cmd/botfilter/main.go`

**Interfaces:**
- **Lottery** (C1, C4, E11), as a `Policy`:
  - **During the entry window** `[0, entry_window_ms)`: record the entry (with `dedupe`, one entry per buyer; without it, every visit is an entry) and reply E10 `entered` with `retry_at_ms = entry_window_ms`.
  - **At the window's end**, draw `min(tokens, entries)` positions via seeded partial Fisher–Yates. When dedupe is off, a duplicate win consumes its position and leaves one token per identity. An issued token expires at `draw + token_ttl_ms`, and the winner becomes eligible to pass at `draw + notify`.
  - **After the draw**, provide a winner's remaining notification delay through `entered` and `retry_at_ms`. Allow a valid winner to pass repeatedly until expiry. Expired winners are blocked and count as `token_expired`. Losing or late identities get `not_selected`.
  - **Metrics.** Emit the lottery metrics from C6 and P2c D15, including human and bot token counts.
- **Bot filter** (E4):
  - The simulation traffic generator supplies each attempt's actor type. Use seeded per-identity draws and the configured `detect_prob` or `false_positive_prob`. Apply `inspect_time` to screened traffic.
  - A flagged `deny` results in `403 blocked`. A flagged `tarpit` passes after `delay_ms`. Challenge completion and abandonment follow P2c D8, including the bot solve probability supplied with run configuration. The same identity can reuse a solved challenge during the run.
  - **Metrics.** Emit `pass|deny|challenge|tarpit`, actor-specific blocked counts and abandonment as in C6 and P2c D15.

- [ ] **Step 1: Write the failing tests:**

```go
func TestLotteryDrawIsSeededAndBounded(t *testing.T) // 100 entries, tokens: 15 → 15 winners; same entries + seed → same draw
func TestLotteryDedupe(t *testing.T) // dedupe true: buyer 7 enters 5 times → one entry; dedupe false → 5 entries (better odds)
func TestLotteryTokenSingleBuyer(t *testing.T) // another buyer's token is refused; an expired winner is blocked
func TestLotteryLateEntrantNotSelected(t *testing.T) // a first visit after the draw yields not_selected
func TestBotFilterActions(t *testing.T) // fixed detect/false-positive probabilities cover deny, tarpit delay and challenge outcomes by actor
```

- [ ] **Step 2:** Run `cd services && go test -race ./internal/gate/... -run 'Lottery|BotFilter'`. Expected: FAIL.
- [ ] **Step 3:** Implement both policies and both `main.go` files.
- [ ] **Step 4:** Run `cd services && go test -race ./internal/gate/... && golangci-lint run ./internal/gate/... ./cmd/lottery/... ./cmd/botfilter/...`, then the join `make go-test go-lint` if Task 7's join came earlier. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Real-run facts for refunds and the Valkey value (Rust + Go mirror)

**Gate C1, Group 2.** Runs in parallel with Task 15.

**Files:**
- Modify: `schema/src/flashsale/real.rs`, `sims/flashsale/model/src/real.rs`, `sims/flashsale/model/tests/real.rs`, `cli/internal/engine/types.go`, `testdata/real/real-run-input.json`

**Interfaces:**
- Produces (append-only; serde defaults keep old JSON valid):
  - `PaymentStatus::{Authorized, Pending, Canceled, Refunded}` in P6b's order (X3), only when P6b Task 1 has not already added them;
  - `SkuRow { …, #[serde(default, skip_serializing_if = "Option::is_none")] pub cache: Option<i64> }`;
  - Go: `PaymentStatusRefunded = "refunded"`, and `SkuRow.Cache *int64` with tag `json:"cache,omitempty"`.
- `real_summary`:
  - a `Refunded` payment is one capture plus one refund for its order (`OrderFacts.refunds`, B10). A refunded payment whose order is missing is not an orphan. This gives the same check results as P6b's rule (only `Captured` counts as a capture); if P6b landed first, keep its mapping and add only the `refunds` count;
  - `Authorized`, `Pending` and `Canceled` never count as captures (P6b);
  - with `cache` set, report it through `SkuOutcome.cache_value`. Preserve the SQL observation in `row_value`, as in the Exact model (B7).
  - every check still goes through `checks::evaluate`.
- Events: an order created on the direct path is attributed to the worker box; on the other paths, to the checkout box.

- [ ] **Step 1: Write the failing tests** (`sims/flashsale/model/tests/real.rs`):

```rust
#[test] fn refunded_capture_on_cancelled_order_matches() // order cancelled + payment refunded → payment_order_match pass
#[test] fn captured_on_cancelled_without_refund_fails()   // order cancelled + payment captured → payment_order_match fail 1
#[test] fn cache_value_is_reported()                       // preset 08 request, SkuRow.cache Some(7) → summary cache Some(7), row_value remains the SQL observation
#[test] fn old_input_without_new_fields_parses()           // the P6a fixture literal (no cache, no refunded) → same summary as before this task
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-sim-flashsale --test real`. Expected: FAIL.
- [ ] **Step 3:** Implement. Add one refunded payment and one `cache` value to `testdata/real/real-run-input.json`. The Go test `TestRealRunInputMatchesFixture` (strict decoding) then forces the mirror change. Run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/real/real-run-input.json`.
- [ ] **Step 4:** Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo fmt -p failcraft-schema -p failcraft-sim-flashsale && make cli-wasm && cd cli && go test -race ./internal/engine/...`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: Real-mode support rules and Compose rendering of the P2b boxes

**Gate C1, Group 2.** Runs in parallel with Task 14. Before dispatch, check PQ1's outcome.

**Files:**
- Modify: `cli/internal/flashsale/design.go` (`Unsupported`, with `topologyOK` deleted per E2), `design_test.go`, `render.go` (`proxies` covers every store-like role, and the upstream port comes from the target kind), `render_test.go`, `cli/internal/stack/service.go` (`Secrets`), `cli/internal/stack/state.go` (missing secrets are generated on load)
- Create: `cli/internal/flashsale/render_async.go`, `render_async_test.go`, `testdata/compose-preset06.golden.json`, `testdata/compose-preset08.golden.json`

**Interfaces:**
- Produces:
  - `Secrets` gains `Valkey`, `RabbitMQ` and `GateKey` (JSON `valkey`, `rabbitmq`, `gate_key`). Each is 32 hex characters, generated when missing and saved.
  - `Unsupported()` returns one line per problem, in design order:
    - kinds outside the E2 list: `box <id>: kind <k> has no real-mode implementation yet (simulation only)`;
    - a second box of a kind: `box <id>: real mode runs at most one <kind> box`;
    - flavors: `box kv: flavor redis runs for real in P9`;
    - strategies (`kv_decr`, `redis_lock`, `advisory_lock`): `box pg: strategy <s> runs for real in a later phase`;
    - brokers ≠ rabbitmq and relay `cdc`: the messages from Tasks 6 and 9;
    - non-default settings outside the scope table: `box checkout: stock_check replica is simulation only`, plus `gc_pause`, `locking_read`, `payment_retry.max_attempts > 1`, postgres `replication`, payment `capture/pending/webhooks/rate_limit_per_s` (`… needs P6b's fakepay`), pooler flavors ≠ pgbouncer and `pin_prob`;
    - gate kinds until Task 20.
  - Rendering, one function per kind in `render_async.go`:
    - **`connection_pooler`:** service `<id>` from `pgbouncer`, E7 env, health `pg_isready -h 127.0.0.1 -p 5432`, `DependsOn` its upstream healthy. Its own `upstream` link goes through a proxy `upstream-<pg>`.
    - **`cache_kv`:** service `<id>` from `valkey`, `--requirepass $VALKEY_PASSWORD --maxmemory-policy noeviction --save "" --appendonly no`. With `replication: async{replicas}`: services `<id>-r<i>` with `--replicaof fc-toxiproxy <port of replication-<id>-r<i>> --masterauth …`. Health `valkey-cli -a … ping` (password via `REDISCLI_AUTH`).
    - **`queue_stream`:** service `<id>` from `rabbitmq` with `RABBITMQ_DEFAULT_USER=failcraft` and the generated pass; health `rabbitmq-diagnostics -q ping` (interval 5 s, retries 24); ports 5672 and 15672.
    - **`worker`, `outbox_relay`, `reservation_expiry`, `reconciler`:** `failcraft-services` with `Command: ["/worker"]` and so on. `FAILCRAFT_CONFIG` holds the JSON of the Task 8–11 `Config`. DSN, AMQP, Valkey and pay URLs point at the matching Toxiproxy proxies; `Hardened`. The worker renders `replicas` services `<id>-<n>`.
    - **checkout:** gains `Store.Kind`, `Orders`, `Queue` and the Valkey/AMQP env.
  - Toxiproxy proxies: one per `(role, target)` for roles `stock_store`, `order_store`, `outbox_source`, `queue_producer`, `queue_consumer`, `payment_provider` and `upstream`, plus `replication-<kv>-r<i>`. Each role takes its own port range (+1000 apart, from 15432), and the upstream port depends on the target kind: postgres 5432, pooler 5432, cache_kv 6379, queue 5672, payment 8080.
  - `MemEstimateMiB` (to be measured in Task 18): valkey 64, rabbitmq 400, pgbouncer 32, each job service 48.

- [ ] **Step 1: Write the failing tests:**

```go
func TestUnsupportedNamesEveryMissingPiece(t *testing.T) // table: preset 08 → none; 08 with kv flavor redis → "box kv: flavor redis runs for real in P9";
    // 08 with broker kafka → the Task 6 message (PQ1 fallback); 04 + a second postgres → "box pg2: real mode runs at most one postgres box";
    // 04 with checkout stock_check replica → "box checkout: stock_check replica is simulation only"; presets 01–07 → none
func TestRenderPreset06Golden(t *testing.T) // Services(preset 06) marshalled == testdata/compose-preset06.golden.json (update with -update, as P6a's preset-1 golden)
func TestRenderPreset08Golden(t *testing.T) // includes kv, kv-r0, orders, relay, worker-0..2, recon, expiry, proxies replication-kv-r0 and stock_store-kv
func TestEveryClientGoesThroughToxiproxy(t *testing.T) // preset 08: every FAILCRAFT_DSN/AMQP/VALKEY/PAY_URL host is fc-toxiproxy; no secret appears in Command
func TestPoolerFrontsPostgres(t *testing.T) // preset 04 + bouncer (checkout→bouncer stock_store, bouncer→pg upstream) → checkout DSN via stock_store-bouncer; bouncer DB_HOST fc-toxiproxy:upstream-pg port
func TestSecretsGeneratedOnLoad(t *testing.T) // a P6a state file without valkey/rabbitmq/gate_key → LoadState fills all three (32 hex) and saves; a second load keeps them
func TestLegacyPreset1GoldenUnchanged(t *testing.T) // the P6a preset-1 golden still matches byte for byte
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/flashsale/... ./internal/stack/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd cli && go test -race ./internal/flashsale/... ./internal/stack/... && golangci-lint run ./internal/flashsale/... ./internal/stack/...`, then the join `make go-test go-lint` once Task 14 is done. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 16: Reset, snapshot, gauges and settling for every stock layout and async box

**Gate C1, after Tasks 14 and 15.** Step 1 is the Group 2 join.

**Files:**
- Create: `cli/internal/flashsale/stores.go`, `valkey.go`, `rabbit.go`, `pgbouncer.go`, `stores_test.go`, `stores_integration_test.go`
- Modify (X4: never beside P6b's `run` work): `cli/internal/flashsale/db.go` (`ResetForRun` truncates the new tables and seeds per layout), `cli/internal/run/run.go` (endpoints, reset order, settle, gauges), `collector.go` (`Drains`, `Add`), `metrics.go` (`RealMetricIDs` for the new kinds), `run_test.go`, `metrics_test.go`, `cli/cmd/failcraft/run.go` (`stackDeps` fills the new endpoints), `cli/go.mod` (valkey-go)

**Interfaces:**
- Produces:

```go
// flashsale/stores.go
type Layout string // "row" | "units" | "buckets" | "kv" — from the stock store's kind and strategy
func StockLayout(d Design) (layout Layout, buckets int)
func ResetForRun(ctx context.Context, conn *pgx.Conn, scenario json.RawMessage, layout Layout, buckets int) error // TRUNCATE orders, idempotency_keys, units, stock_buckets, outbox RESTART IDENTITY; seed skus + units/buckets (E12)
func Snapshot(ctx context.Context, conn *pgx.Conn, t0 time.Time, offset time.Duration, layout Layout, kv *Valkey) (engine.DbSnapshot, error) // stock per layout; Cache from kv
func Gauges(ctx context.Context, conn *pgx.Conn, d Design, kv *Valkey, mq *RabbitAdmin, pb *PgBouncerAdmin) (map[string]float64, error)
// flashsale/valkey.go
type Valkey struct { /* primary + replica endpoints, password, Toxiproxy client */ }
func (v *Valkey) Reset(ctx context.Context, skus map[string]int64, lagMS, jitterMS uint32) error // canonical roles (E5): proxy upstream → primary, REPLICAOF NO ONE, FLUSHALL, replicas REPLICAOF via their proxies, lag toxic, SET stock:*, wait for master_link_status:up and equal offsets (≤ 10 s)
func (v *Valkey) Values(ctx context.Context, skus []string) (map[string]int64, error) // read from the current primary = the Toxiproxy upstream of stock_store-<kv>
// flashsale/rabbit.go — management API over the published loopback port, basic auth from Secrets
func (r *RabbitAdmin) Queue(ctx context.Context, name string) (ready, unacked int, err error)
// flashsale/pgbouncer.go — admin console, simple protocol
func (p *PgBouncerAdmin) Pools(ctx context.Context) (server, client int, err error)
// run
type Endpoints struct { LB string; Entry string; Checkouts, Jobs, Gates []string; Fakepay string } // Entry = the box buyers link to (P6a: LB)
func (c *Collector) Add(id string, n uint64) // a CLI-side counter sample in the current bucket (used by Task 17)
```

- **Reset order** (Review Focus 2, E9):
  1. jobs `/admin/reset` (body with `payment_window_ms`);
  2. `ResetForRun`;
  3. `Valkey.Reset`;
  4. checkouts `/admin/reset` (with `payment_window_ms`);
  5. fakepay `/admin/reset` (`{"seed"}` only: its decoder is strict);
  6. jobs `/admin/start` right before `t0`.
- **Settle** waits until fakepay has nothing in flight **and** every job reports `pending == 0`, at most 30 s. A timeout is an error: "async work did not settle in 30 s: <box>=<pending>".
- **Gauges** (B13), polled each bucket:
  - `stock_remaining{sku}` per layout;
  - `stock_drift{sku}` = kv value − (initial − count of live orders) (kv only; transiently negative while claims are in flight, documented);
  - `outbox_pending{box=<relay>}`;
  - `queue_depth{box=<queue>}`, `inflight{box=<queue>}`;
  - `dead_letters_total{box}` as a counter delta of the DLQ length;
  - `server_connections{box=<pooler>}`, `client_connections{box=<pooler>}`.
- `Drains`: the drain endpoints of jobs and gates, besides the checkouts.

- [ ] **Step 1: Join check.** Run `make go-test go-lint`. Expected: PASS.
- [ ] **Step 2: Write the failing tests:**

```go
func TestStockLayout(t *testing.T) // presets 01–04 row, 05 row, 06 units, 07 buckets 8, 08 kv
func TestRealMetricsMatchModel(t *testing.T) // extended (P6a-25): for presets 05–08, RealMetricIDs == the IDs the WASI model run emits; any model-only ID needs an entry in modelOnlyIDs with a reason (expected empty)
func TestResetClearsAsyncState(t *testing.T) // integration: up preset 08 (compose via the Task 15 renderer); leave 50 messages queued, 20 unsent outbox rows, 10 pending orders, Valkey 3;
    // run the reset sequence → queue and DLQ empty, outbox empty, orders empty, Valkey == scenario stock on primary and replica, order ids restart at 1
func TestSnapshotPerLayout(t *testing.T) // integration: units (count free), buckets (sum), kv (Cache = primary value)
func TestSettleWaitsForAsyncWork(t *testing.T) // fake job endpoints reporting pending 3 then 0 after 500 ms → settle returns after ≈500 ms; stuck at 3 → error naming the box after the 30 s cap (cap overridable in the test)
func TestGaugesForPreset08(t *testing.T) // integration: gauges contain stock_drift{sku="…"}, outbox_pending{box="relay"}, queue_depth{box="orders"}, inflight{box="orders"}
```

- [ ] **Step 3:** Run `cd cli && go test -race ./internal/flashsale/... ./internal/run/...`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run `make go-test go-lint && cd cli && go test -race -tags integration ./internal/flashsale/... ./cmd/failcraft/...` (with `make services-image` first). Expected: PASS. P6a's integration tests are unchanged and green.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 17: Valkey failover from `Scenario.faults`

**Gate C1, after Task 16.** Check X2 first: if P6b has `FromScenario`, add only the `failover` case to it.

**Files:**
- Create: `cli/internal/faults/scenario.go`, `scenario_test.go`
- Modify (X4): `cli/internal/faults/faults.go` (kind `failover`, `Executor.Valkey`, `Executor.Counter`), `faults_test.go`, `cli/internal/run/run.go` (scenario faults via `FromScenario`; merged with `Options.Faults` only while P6b Task 10 has not removed it), `cli/cmd/failcraft/run_integration_test.go`

**Interfaces:**
- Produces:

```go
func FromScenario(scenario json.RawMessage) ([]Fault, error) // [{at_ms, target, kind:{kind:"failover"}}] → Fault{AtMS, Role: target, Kind: "failover"}; unknown kind → "fault <i>: kind <k> runs for real in P6b"
// Fault.Kind gains "failover" (no duration). Validate: the role's target must be a cache_kv with replicas ≥ 1, else "fault <i>: failover needs a cache_kv with async replication on role <r>"
type Executor struct { /* P6a fields */; Valkey *flashsale.Valkey; Counter func(id string, n uint64) }
```

- `apply(failover)` runs E5 steps 1–5 and calls `Counter("failover_lost_writes_total{box=<kv>}", lost)`.
- The revert is `ComposeStart(<kv>)` at Cleanup. Roles stay swapped until the next run's `Valkey.Reset`.
- `AppliedFault` records `failover` and `start`.

- [ ] **Step 1: Write the failing tests:**

```go
func TestFromScenario(t *testing.T) // redis-failover.json's faults → one Fault{failover, stock_store}; kind latency → the P6b message
func TestValidateFailoverTarget(t *testing.T) // preset 04 + failover on stock_store → the cache_kv message
func TestFailoverSequence(t *testing.T) // fake Toxiproxy + fake docker + fake Valkey: GET values, kill kv, REPLICAOF NO ONE on kv-r0, POST upstream kv-r0:6379, in that order; Counter gets Σ max(0, r0 − primary)
// run_integration_test.go
func TestFailoverDuringRunLosesWrites(t *testing.T) // up preset 08, scenario redis-failover (lag toxic raised to 50 ms by a test override) → run completes;
    // Σ failover_lost_writes_total{box="kv"} ≥ 1; ledger_summary.faults lists failover + start without error
func TestSecondRunAfterFailoverStartsClean(t *testing.T) // right after the run above, a second run without faults → before load, Values on primary kv == scenario stock;
    // kv-r0 role slave with master_link_status up; proxy stock_store-kv upstream kv:6379; checks pass oversold
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/faults/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint && make services-image && cd cli && go test -race -tags integration ./cmd/failcraft/ -run Failover`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 18: Definition of done for presets 05–08, RAM, conformance and docs

**Gate C1, after Task 17.** Nothing else runs beside it.

**Files:**
- Create: `cli/e2e/dod_async_test.go` (`//go:build e2e`)
- Modify: `cli/e2e/helpers_test.go` (adds `runRealWith(t, scenario, seed, faults)`, `lockWaiters(t) (stop func() int)`, `maxGauge(rf, id)`, `lastGauge(rf, id)`, `histMean(rf, id)`), `cli/internal/flashsale/render.go` and `render_async.go` (measured `MemEstimateMiB`), `render_test.go` (`TestPresetsFitLeanProfile` covers 01–08); shared, re-read first: `Makefile` (`e2e-real` timeout 45m → 90m), `CONTRIBUTING.md`, `README.md`

**Interfaces:**
- Consumes: P6a's e2e helpers (`up`, `runReal`, `down`, `check`, `sumCounter`, `goodput`, `loadConformance`), and B3, B13 and B14.
- `lockWaiters` polls `SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock'` every 100 ms over the stack's superuser DSN (read from the state file), and returns the maximum seen.

- [ ] **Step 1: Write the suite** (spec §8.9; the tests are the deliverable):

```go
func TestPreset5BatchesDecrements(t *testing.T) // 05, default scenario, seed 2a → oversold pass; histMean(batch_size{box="pg"}) > 1;
    // Σ batch_size count < Σ orders_confirmed_total
func TestPreset6NoOversellNoHotLock(t *testing.T) // P6a's preset-2 sweep scenario and its C2 config, run on #6 and #2 with lockWaiters:
    // #6 oversold pass; max waiters #6 ≤ 2 and #2 ≥ 8; goodput(#6) ≥ 1.5·goodput(#2)
func TestPreset6ExpiryReleasesHolds(t *testing.T) // 06 + scenario reservation-ttl-demo → Σ expired_total{box="expiry"} > 0; checks match the conformance expectation for this case
func TestPreset7FalseSoldOut(t *testing.T) // 07 default scenario → undersold warn, value > 0, estimate true; preset 04 same scenario and seed → undersold pass
func TestPreset8FailoverLosesWritesAndReconcilerRepairs(t *testing.T) // 08 + scenario redis-failover → Σ failover_lost_writes_total{box="kv"} ≥ 1;
    // some bucket after at_ms has stock_drift ≠ 0; Σ reconciled_total{box="recon",kind="stock"} ≥ 1; lastGauge(stock_drift) == 0 after settle
func TestPreset8WithoutRepairDrifts(t *testing.T) // same with /boxes/9/repair_stock = false → summary skus[0].cache_value ≠ true_remaining
func TestWorkerCrashDuplicatesOnlyWithoutIdempotency(t *testing.T) // 08 on the direct path (patch: drop relay, add checkout→orders queue_producer),
    // worker crash_prob 0.2 → idempotent false: duplicate_orders fail; idempotent true: duplicate_orders pass
func TestPgBouncerTransactionModeRuns(t *testing.T) // 04 + bouncer {pgbouncer, transaction, pool_size 10, max_client_conn 1000, pin_prob 0} →
    // oversold pass; maxGauge(server_connections{box="bouncer"}) ≤ 10; pool_wait_ns{box="bouncer"} count > 0
func TestAsyncConformanceVectorsHoldOnRealInfra(t *testing.T) // every case of testdata/conformance/flashsale-stores-async.json (B14) as P6a's replay does;
    // a case whose design Unsupported() refuses is logged with its lines and skipped; estimate checks skipped (P6a-15)
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH make e2e-real` with OrbStack or Docker on the 16 GB laptop. Expected: PASS.
  - Before changing any threshold (waiters 2/8, goodput 1.5×, batch mean > 1), record the measured values in the report.
  - If an effect does not reproduce, debug it with superpowers:systematic-debugging.
- [ ] **Step 3: Measure RAM.** Run `FAILCRAFT_MEASURE=1 PATH=/opt/homebrew/bin:$PATH make e2e-real`, then set each new `MemEstimateMiB` to `roundUp16(peak × 1.5)`, with the comment `// measured <date> on <machine>: peak N MiB`. Then `make go-test`. Expected: `TestPresetsFitLeanProfile` passes for 01–08 (≤ 7168 MiB).
- [ ] **Step 4: Docs.**
  - `CONTRIBUTING.md`, real-mode section: the supported kinds, strategies and settings (E2 list); the PQ1 outcome; the new integration helpers (`testinfra`).
  - `README.md`: "`--design 1`–`8` run for real".
- [ ] **Step 5:** Run `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 19: Gate and bot fields on the wire (Rust + Go mirror)

**Gate C2, Group 3.** Before dispatch, the controller reconciles C3 and C6 against P2c's landed schedule.

**Files:**
- Modify: `schema/src/flashsale/real.rs`, `sims/flashsale/model/src/real.rs`, `sims/flashsale/model/tests/real.rs`, `sims/flashsale/model/tests/schedule.rs`, `cli/internal/engine/types.go`, `testdata/real/real-run-input.json`

**Interfaces:**
- Produces (append-only; every new field has a serde default and is skipped at its default):
  - `BuyerPlan` gains `bot: bool`, `bot_score: u8`, `direct: bool` and `patience_ns: Option<u64>`, from P2c's `PlannedBuyer` (C3);
  - `RequestKind::Poll`;
  - `Outcome::{Queued, Entered, NotDrawn, Blocked}`, appended in that order after every variant present, P6b's `PaymentPending` included (X3).
  - Go: `KindPoll`, `OutcomeQueued`, `OutcomeEntered`, `OutcomeNotDrawn`, `OutcomeBlocked`; `BuyerPlan.Bot`, `BotScore`, `Direct`, `PatienceNs *uint64`.
- `real_summary`:
  - gate-only entries (`queued`, `entered`) are not purchase outcomes;
  - `not_drawn` and `blocked` end the buyer with no order;
  - sold-out rejections still count only `sold_out`;
  - fairness uses the plan ranks unchanged (C5).

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn schedule_carries_bot_fields()          // preset 10 + scenario with bots → plans with bot true have bot_score and direct per P2c's schedule; humans bot false
#[test] fn gate_entries_are_not_outcomes()        // ledger with queued×3 then ok for buyer 1 → buyer 1 counted once as ok; the queued entries do not change checks
#[test] fn blocked_and_not_drawn_have_no_order()  // a blocked buyer and a not_drawn buyer → no OrderFacts, no undersold contribution
#[test] fn old_ledger_parses()                    // the Task 14 fixture without the new fields → identical summary
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-sim-flashsale --test real --test schedule`. Expected: FAIL.
- [ ] **Step 3:** Implement. Extend the fixture with one `poll` entry; `TestRealRunInputMatchesFixture` then forces the mirror. Biome-format the fixture.
- [ ] **Step 4:** Run `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo fmt -p failcraft-schema -p failcraft-sim-flashsale && make cli-wasm && cd cli && go test -race ./internal/engine/...`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 20: Gate rendering and the generator's gate flow

**Gate C2, after Task 19.**

**Files:**
- Create: `cli/internal/flashsale/render_edge.go`, `render_edge_test.go`, `testdata/compose-preset09.golden.json`, `testdata/compose-preset10.golden.json`
- Modify: `cli/internal/flashsale/design.go` (the gate kinds become supported; `replicas > 1` is named, E3), `cli/internal/loadgen/loadgen.go`, `classify.go`, `loadgen_test.go`, `cli/internal/run/run.go` (`Entry` is the generator target; gates get `/admin/reset {seed, stock}` and `/admin/start` at `t0`; ledger cap), `metrics.go` (`RealMetricIDs` for gates), `metrics_test.go`

**Interfaces:**
- Produces:
  - Gate services `<id>` from `failcraft-services` with `Command: ["/waitingroom"]`, `["/lottery"]` or `["/botfilter"]`, `FAILCRAFT_CONFIG` = the Task 12 `Config` (`Upstream` = the base URL of the `http` downstream box), `FAILCRAFT_GATE_KEY` from `Secrets.GateKey`; `Hardened`; port 8080 published on loopback. Gates take no Toxiproxy hop: they are in-path HTTP like the LB.
  - `loadgen.Config` gains `Origin string`: the URL a `direct` plan targets, which is the first non-gate box behind the gates.
  - `Classify(status, body, err)` adds `queued`, `entered`, `not_drawn` and `blocked`, reading E10 bodies (`poll_after_ms` and `retry_at_ms` are returned too, through a new `Hint` field in the result).
  - **The buyer chain** (C4, E10):
    - every request carries `Failcraft-Bot-Score: <plan.bot_score>`, plus `Cookie: fc_gate=<v>` once a `Set-Cookie` arrived;
    - `queued` → the next send is intended at `done + poll_after_ms`, kind `poll`, same attempt;
    - `entered` → intended at `t0 + retry_at_ms`;
    - stop when `arrive_ns + patience_ns` or `End` passes;
    - `not_drawn` and `blocked` end the buyer;
    - an admitted reply resumes the P2a retry rules;
    - polls count against `MaxInFlight` like any request.
  - **`ErrLedgerFull`:** the ledger reached 1,000,000 entries. The run fails with exit code 3 and the message "the ledger limit (1,000,000 requests) was reached: lower buyers or raise poll_ms".

- [ ] **Step 1: Write the failing tests:**

```go
func TestRenderPreset09Golden(t *testing.T)  // waitingroom service upstream http://lb:8080 (the LB service), gate key env present, no secret in Command
func TestRenderPreset10Golden(t *testing.T)  // filter → lottery → lb chain via upstream URLs
func TestUnsupportedGateReplicas(t *testing.T) // waiting_room replicas 2 → "box wr: replicas > 1 needs shared admission state (simulation only)"
func TestGeneratorPollsUntilAdmitted(t *testing.T) // fake gate: queued (poll_after_ms 20) twice, then proxies ok → ledger kinds first/poll/poll,
    // outcomes queued/queued/ok; intended times 20 ms apart (±5 ms after the previous done); the cookie is echoed on every poll
func TestGeneratorPatienceAndEnd(t *testing.T) // always queued, patience 100 ms, poll 30 ms → 4 entries then the buyer stops; End cuts polls too
func TestGeneratorEnteredWaitsForDraw(t *testing.T) // entered retry_at_ms 300 → next intended = t0 + 300 ms; not_drawn ends the buyer; blocked ends the buyer
func TestDirectPlanSkipsGates(t *testing.T) // plan direct true → its request goes to Origin, not Target; bot score header present on both
func TestLedgerCapFailsLoudly(t *testing.T) // cap lowered by a test hook to 50; a gate that always queues → Run returns ErrLedgerFull with the documented message
func TestRealMetricsMatchModel(t *testing.T)  // extended to presets 09–10 (C6)
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/flashsale/... ./internal/loadgen/... ./internal/run/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint && make services-image && cd cli && go test -race -tags integration ./cmd/failcraft/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 21: Definition of done for presets 09–10, RAM and docs

**Gate C2, after Task 20.** Nothing else runs beside it.

**Files:**
- Create: `cli/e2e/dod_edge_test.go` (`//go:build e2e`)
- Modify: `cli/internal/flashsale/render_edge.go` (measured `MemEstimateMiB`), `render_test.go` (`TestPresetsFitLeanProfile` 01–10); shared, re-read first: `CONTRIBUTING.md`, `README.md`

**Interfaces:**
- Consumes: Task 18's helpers, plus `fairness(rf) float64` (the `fairness` check value) and `ledgerCount(ledger, outcome) int`.

- [ ] **Step 1: Write the suite:**

```go
func TestPreset9FairnessDiffersByMode(t *testing.T) // 09, default scenario, seed 2a, /boxes/<wr>/mode fifo vs random → fairness(fifo) ≥ fairness(random) + 0.15; oversold pass in both
func TestPreset10DemandDecoupled(t *testing.T) // 10 with buyers.count N (scenario value) and 4N → Σ requests_total{box="checkout"} ratio (4N/N) ≤ 1.15;
    // Σ requests_total{box="lottery",outcome="entered"} ratio ≥ 3.5; oversold pass in both
func TestPreset10BotFilterBeforeDraw(t *testing.T) // 10 with scenario bots share 0.3 → bot share among winners (ledger ok by plan.bot) < bot share among lottery entrants
func TestEdgeConformanceVectorsHoldOnRealInfra(t *testing.T) // testdata/conformance/flashsale-edge.json (C7), same rules as Task 18
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH make e2e-real`. Expected: PASS. Record the measured fairness values and ratios before changing any threshold.
- [ ] **Step 3: Measure RAM** as in Task 18 Step 3, for the gate services. `TestPresetsFitLeanProfile` covers 01–10.
- [ ] **Step 4: Docs.**
  - `CONTRIBUTING.md`: the gate protocol (E10), the bot score header (E4), the gate replica limit (E3).
  - `README.md`: "`--design 1`–`10` run for real".
- [ ] **Step 5: Manual end-to-end check.**
  1. Run `./bin/failcraft up flashsale --design 9`, confirm, and click **Run** in the local UI. Expected: live metrics, the buyers' `queued` counts, and a fairness check value.
  2. Repeat with `--design 8`, using the scenario `redis-failover`. Expected: the drift rises after the failover and returns to 0.
  3. Run `./bin/failcraft down --purge --yes`, then `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Self-review

- **Spec coverage:**

  | Requirement | Where |
  | --- | --- |
  | §8.8 services: worker, outbox relay, reservation expiry, reconciler, waitingroom, lottery | Tasks 8–13 |
  | §7.3 defaults: Valkey 9.1, RabbitMQ 4.4 (queue default), PgBouncer | Tasks 1, 6, 15 |
  | §7.5 checks: shared code | Tasks 14, 19 |
  | §7.7 "names the missing pieces" | Task 15 `Unsupported` |
  | §8.7 Toxiproxy between services; faults from the scenario | Tasks 15, 17 |
  | §8.9 DoD #6, #7, #8 | Task 18 |
  | §8.9 DoD #9, #10 | Task 21 |
  | §8.7 laptop profile (Lean ≤ 7 GB) | Tasks 18, 21 |
  | §10 secrets and hardening | Global Constraints; Tasks 12, 15 |
  | §9 conformance vectors (fakepay, checkout) | Tasks 18, 21 (the fakepay refund vectors belong to P6b Task 2) |

  - Gap, deliberate: real-mode CDN and rate limiter, if P2c puts them in presets 09–10. C2 assumes it does not; if it does, the controller adds a task (rate limiter = nginx `limit_req` on the LB; CDN = Varnish, P9).
- **Step scan:** every code step names its file, signature and pinned values. Bodies appear only where the tests leave a real choice: the group-commit transaction, the gate admission rules and the failover order. No step says "handle edge cases".
- **Type consistency:**
  - `Stock.Confirm` returns `(bool, error)` in Tasks 3, 4, 7, 8 and 10.
  - `Config` JSON names (`box_id`, `orders`, `stock`, `queue`, `payment`) are the same in Tasks 7–11 and Task 15's renderer.
  - `Endpoints.Entry`, `Collector.Add` and `Executor.Counter` are defined in Task 16 and used in Tasks 17 and 20.
  - `Outcome`, `RequestKind` and `PaymentStatus` additions are appended in Tasks 14 and 19 only.
- **Review Focus:** all five are pinned (Tasks 4, 8, 9, 10, 12, 13, 16, 17), plus the settle and ledger-cap cases.
- **Proportion:** the plan is about as long as the spec and shorter than P6a's plan, although it has more tasks. Code blocks hold only signatures and test names with their assertions.

**Rulings needed from the owner or controller:** E3 (gate replicas), E4 (bot filter instead of CrowdSec until P9), PQ1 (preset 08 on RabbitMQ), P6c-1 (package-scoped parallelism), and the deviations E6 (publisher nack instead of a block) and E8 (per-replica coalescer).
