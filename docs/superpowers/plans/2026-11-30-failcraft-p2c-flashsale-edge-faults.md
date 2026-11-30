# Failcraft P2c: FlashSale Edge and Faults — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extend sim `"flashsale"` with the edge (CDN, bot filter, rate limiter, waiting room in all four modes, lottery with invite tokens), a bots box, the missing buyer behaviours (decorrelated jitter, refresh storms, abandonment, clock skew against a sale start), a role-targeted fault timeline in `Scenario.faults`, and presets 9–10. Everything is exact and deterministic, and every existing golden stays byte-identical.

**Architecture:**

- **Schema** (`failcraft-schema`, module `flashsale`): new `BoxConfig` variants, one new role, optional scenario fields and new reason variants. Every addition is optional or a new enum variant, so P2a and P2b JSON parses and round-trips unchanged.
- **Sim crate** (`sims/flashsale/model`):
  - an **edge pipeline**: each source (buyers, bots) owns a chain of edge boxes in front of its core front (LB or checkout). Each hop answers `Pass`, `Held` or `Reject`;
  - one file per edge box under `src/edge/`, each holding a small, pure state machine with its unit tests;
  - `src/traffic.rs` for bots, identity traits and the sale-start rule;
  - `src/faults.rs` for the fault timeline. Its hooks sit at the existing call sites: store statements, store connects, payment calls and the rate-limiter backend.
- **Checks:** the six §7.5 definitions are unchanged. `CheckFacts` gains `owners`, so a bot that buys through many accounts counts as one buyer for `per_user_limit`. Bot accounts rank after every human, which pulls `fairness` down when bots win.
- **Data:** presets 9 and 10, four scenarios, a new conformance file and a new golden file. Each is picked up by the existing harness (Rust, wasm, client and e2e via `/lab/run/`).

**Tech Stack:** Rust 1.99.1 (edition 2024), serde + schemars 1.2, `failcraft_engine_core` (`Xoshiro256PlusPlus`, `rand_core` 0.10, `splitmix64`), libm 0.2, hdrhistogram 7.6. TypeScript 5.9, Vitest 5, Playwright 1.65 via the existing harness. Go 1.26 (one test file). Node 26.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §7.1 (arrive through the edge, a waiting room or a lottery), §7.2 rows 9–10, §7.3 *Traffic* and *Edge* rows, §7.4 (bot share, retry policy, fault timeline), §7.5, §7.7 (typed roles; "Faults target roles, not box instances"), §8.4 (determinism rules). **Roadmap:** [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md), row P2c. **Conventions and landed API:** [`2026-11-29-failcraft-p2a-flashsale-core.md`](2026-11-29-failcraft-p2a-flashsale-core.md), its brief, and the P2a ledger rulings P2a-1…26. **Real-mode fault shape:** P6a ruling A11 and the landed `cli/internal/faults/faults.go`.

**Spec rows this plan implements (verbatim, §7.3):**

| Box | Key behaviours modelled |
|---|---|
| Buyers | think time, double-clicks, refresh storms, retry policy (none, fixed, exponential + full/decorrelated jitter), abandonment, client clock skew (Flipkart × Xiaomi 2014) |
| Bots | ignore per-user limits, call the API directly, adapt to defences, share of traffic |
| CDN / edge cache | hit ratio, request collapsing, stale-while-revalidate (naive vs async), TTL-expiry stampede, convoy effect |
| Bot filter / WAF | bot-score thresholds, false positives, challenge-induced abandonment, tarpit |
| Rate limiter | leaky vs token bucket; fixed (2× burst at the boundary) vs sliding window; per-instance limits multiply with replicas; Redis fail-open vs fail-closed; 429 + `Retry-After` retry waves |
| Waiting room | FIFO, random, fair timestamp (signed cookie), shuffled pre-queue; live outflow rate; session expiry; overshoot from stale global state |
| Lottery / invite tokens | entry window, draw, token issuance, bot filtering before the draw |

**Out of scope** (with owner):

- **DNS / GSLB.** The box-docs README lists `dns` under P2c, but the roadmap row does not. Its behaviours (TTL-bounded failover, resolvers that ignore TTL) need a multi-region topology that no plan models yet. Proposed: P9. *Controller: reconcile the README's `available_from` for `dns`.*
- **Cache-stampede protection (leases / XFetch, §7.4)** on the `cache_kv` box: P2b, since it owns that box. At the edge, the CDN's `collapsing` already covers stampedes.
- **Workspace UI:** P2c only keeps `sims/flashsale/ui` compiling and its mirrors exact. Inspector hints for edge fields, box defaults for new kinds, offering presets 9–10 in the workspace and flipping `available` in `apps/web/lib/content/presets.ts` are P3b.
- **Real mode** for presets 9–10, and `Scenario.faults` as the real-mode fault source: P6b/P6c. The `failover` kind and the `unavailable` error code are model-first. P6b must add them to Go's `faults.Validate` and the real metric vocabulary (A6).
- **Flow-engine models** for the new boxes: P5.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Leave all changes in the working tree. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** every JS command runs with `PATH=/opt/homebrew/bin:$PATH` (Node 26).
- **Kubernetes and cloud:** P2c has no Kubernetes, cloud or Docker work. Never run `gcloud`, `kubectl` or `helm` against the owner's contexts, and never read or modify `~/.kube`. Any Kubernetes work must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo or a tmp dir. No task here needs one; if a step seems to, stop and report BLOCKED.
- **Dependencies:** P2c adds no crate and no third-party dependency, and `Cargo.lock` does not change. The edge modules live inside `failcraft-sim-flashsale`.
- **Formatting:** before reporting, run `cargo fmt -p <each crate you touched>` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the JS/TS/JSON paths you touched>`. Scope both to your own paths, because other lanes edit in parallel.
- **Determinism:** the same request and engine version give an identical `result_hash` and `output_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit.
- **Goldens:** goldens change only with a documented reason. **P2c changes none:**
  - With no edge box, no bots box, no `sale`, `refresh`, `patience_ms` or `faults`, no `decorrelated_jitter` and `reject_before_start` false, every event, draw and recorded metric is exactly as before P2c.
  - Every lane-A task (3–11) proves it by running the existing golden test without `UPDATE_GOLDENS`.
  - P2c's goldens go into the new file `testdata/goldens/flashsale-traffic-edge.json`.
  - The name must sort **after** `flashsale-presets.json`. `engine/registry/src/lib.rs` tests and `packages/engine-wasm/test/determinism.test.ts` take the first flashsale golden by sorted file name and edit `boxes[2]` and `boxes[3]` of it.
- **Engine version:** unchanged. Old runs replay identically, and the owner bumps the version at release.
- **Time and maths:** virtual time is integer nanoseconds (`u64`), with no `f64` time. Rate arithmetic (tokens, outflow budgets, windows) is integer, widened to `u128` where a product can overflow. Use `libm` only, never platform transcendental functions.
- **Ordering:** never iterate a `HashMap` or `HashSet` in engine logic. Use `BTreeMap` or `Vec`.
- **Seeds and IDs:**
  - Seeds are 16-char lowercase hex strings.
  - Metric IDs are `name{label="value",...}` with labels sorted (`metric_id`).
  - `u64` JSON fields stay ≤ 2^53 − 1.
- **Inputs:**
  - Every new input type has `#[serde(deny_unknown_fields)]`.
  - Field-less variants of internally tagged enums are `{}` structs (ruling P2a-26).
  - Every new optional field is `#[serde(default, skip_serializing_if = …)]`, so P2a/P2b JSON round-trips byte-identically.
  - Output types stay lenient.
- **Hot path:** `Model::handle` does no per-event heap allocation.
  - Per-identity state lives in `Vec`s reserved in `init`, sized `buyers.count + bot accounts`.
  - Edge queues use `VecDeque`s reserved in `init`.
  - Metric handles are registered once in `init`.
  - No `String` or `format!` after `init`.
- **No panics on input:** every invalid design, scenario or fault gives `Err(String)` naming the box id, `scenario`, or `fault <i>`. No input divides by zero.
- **Common random numbers:**
  - Human behaviour draws depend only on seed + `scenario.buyers` (+ `scenario.sale`).
  - Bot draws depend only on seed + `scenario.bots`.
  - Per-identity edge traits come from `trait_rng` (D16).
  - Box randomness comes from that box's own `box/{id}/…` stream.
  - Adding, removing or reordering an edge box never shifts a human or bot draw.
- **Clippy:** Tasks 3–11 run `cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Task 13 runs it strict (precedent P2a-16).

## Review Focus

These are the inputs most likely to break things for a real user that no feature test would naturally cover. Each one has a pinned test in the owning task.

1. **Hostile edge or fault configs from a share link:** `rate_per_s: 0`, `outflow_per_s: 0`, `poll_ms: 1`, two waiting rooms, an edge box behind a load balancer, a bots box with no `scenario.bots`, a fault on a role the design lacks, on `http`, overlapping faults on one role, `latency` without `latency_ms`. Each must give one clear error naming the box or `fault <i>`, never a panic, a division by zero or a wasm trap. Tests: Task 3 `rejects_invalid_edge_designs` and `rejects_invalid_faults`; Task 13 validation vectors through wasm.
2. **Attempts an edge box holds when capacity never frees or the run ends:** a room with outflow 1/s, a full `max_active`, entries after the draw. The run must finish without `truncated`. Held attempts are neither errors nor failed checks. Tests: Task 8 `held_attempts_end_with_the_run`, Task 9 `late_entries_are_not_selected`.
3. **Fault boundaries:**
   - a fault at `at_ms: 0`;
   - two adjacent faults (one ends exactly when the next starts);
   - a fault running past the run end;
   - `kill` and `restart` without `duration_ms`.
   Afterwards the locks are released, the store serves again, and confirm/restore compensations land. Tests: Task 11 `fault_boundaries_are_clean` and `kill_releases_locks_and_store_recovers`.
4. **Synchronised client storms:** `Retry-After` waves, refresh storms, buyers hammering before the sale starts. Each must stay bounded by `max_attempts`, `refresh.max` and `patience_ms`, and the run must end on its own. Tests: Task 6 `retry_after_wave_is_synchronized_and_bounded`, Task 4 `refresh_storm_is_bounded`.
5. **Identity-scale and clock edge cases:**
   - the identity cap boundary (5,000,000 accepted, 5,000,001 rejected);
   - a clock skew larger than the sale start, which would give a negative send time;
   - `clock_skew_max_ms: 0` with a sale, which must not change any rank.
   Tests: Task 3 `identity_cap_boundary`, Task 4 `skew_clamps_at_zero_and_zero_skew_keeps_ranks`.

## Assumed contracts (P2b) — reconcile before Task 3

`docs/superpowers/plans/2026-11-30-failcraft-p2b-*.md` did not exist when this plan was written. The rows below list every P2b name this plan relies on. The controller checks each one against the P2b plan and the landed P2b code, then records the outcome here, as P2a did with "Assumed P1 API".

| # | Assumption | Used by | If it does not hold |
|---|---|---|---|
| B1 | P2b adds a Valkey/Redis box with kind tag **`cache_kv`**. `Role` gains P2b's roles (expected: `order_store`, `cache`, `queue_producer`, `queue_consumer`, `lock_backend`). P2c appends **`ratelimit_backend`** unless P2b already added it | 1, 3, 6, 11 | Use P2b's kind name for the backend target in `ROLE_TABLE`, the TS mirror and the tests. If no cache box exists, drop the `ratelimit_backend` role; the limiter then always decides locally, and the two backend tests go |
| B2 | Preset files `testdata/flashsale/presets/05-group-commit.json` … `08-redis-queue.json`, with ids from the content contract. Preset 06 is buyers → `lb` → `checkout` → one stock store (row-per-unit `SKIP LOCKED` strategy) → payment `pay`, with box order `[buyers, lb, checkout, <store>, pay]` | 12, 13 | Preset 09 copies 06's store box verbatim. If 06's shape differs, keep 06's boxes and links and insert `cdn` and `room` between `buyers` and the first http target; recompute the JSON-pointer indexes in Task 12's conformance cases |
| B3 | `validate.rs` keeps `Kind`, the crate-private `ROLE_TABLE: &[(Kind, Role, Kind)]`, `Target`, `fn validate(&FlashSaleParams) -> Result<Topology, String>`, `lb_depths` and the reachability walk. `Topology` keeps `buyers`, `front`, `box_ids`, `checkouts`, `lbs` and `payments`; stores may be generalised | 3 | Apply the same rules to P2b's names; Task 3's tests do not change |
| B4 | `model.rs` keeps the P2a request-flow functions with their signatures: `send`, `route`, `thread_granted`, `connect`, `respond`, `client_result`, `next_try`, `client_timeout`, `client_retry`, `new_attempt`, `start_payment`, `payment_done`, `db_error`, `react`. `Event` keeps the P2a variants and trace keys (P2b appends after index 11). `Effect` keeps `TooManyClients` | 4–11 | Hook P2c into P2b's equivalents. P2c's new `Event` variants start at P2b's last kind index + 1 (D16) |
| B5 | `entities.rs` keeps `Outcome { Ok, SoldOut, PaymentFailed, LimitExceeded, Error }`, `Buyer`, `Attempt`, `NONE`. `metrics.rs` keeps `OUTCOMES` (6 labels), `ERROR_CODES` (4 codes), `outcome_ix` and `Handles` | 4, 5 | P2c appends to whatever P2b left |
| B6 | `buyer_schedule(&Scenario, Seed) -> Vec<PlannedBuyer>` and `backoff_ns(&Backoff, u32, &mut impl Rng) -> u64` are unchanged by P2b | 4 | Task 4 applies its changes to P2b's versions |
| B7 | Every store kind samples a statement's or operation's service time in one function (P2a: `postgres.rs` `start_service`). Every store can abort its live transactions through the wait-timeout removal path (out of the lock and CPU queues, then `abort`) | 11 | Task 11 adds the two hooks per store kind P2b defines |
| B8 | *(optional)* A store with async replicas exposes its replica lag (expected `replica_lag_ms: u32` on the postgres and `cache_kv` configs). Losing the commits younger than the lag is P2b's replication model | 11 | Without it, `failover` is not offered: validation says `fault <i>: failover needs a store with async replicas (not modelled)` |
| B9 | *(optional)* The P2b worker exposes crash/restart with in-flight-job redelivery, e.g. `crash_worker(ctx, worker_ix)` / `restart_worker(ctx, worker_ix)` | 11 | Without it, `FAULT_TABLE` has no `queue_consumer` row ("worker crash at t = 3 s" waits for P2b) |
| B10 | P2b's full fakepay keeps one call entry `start_payment(ctx, a)` and one reply event | 11 | Task 11 hooks P2b's equivalent |
| B11 | P2b writes its own golden file and appends presets 5–8 cases to `testdata/conformance/flashsale.json`. P2c edits neither | 12, 13 | — |
| B12 | P2b adds its kinds to `CATALOGUE`, `BOX_HINTS`, `ROLE_TABLE` and `ROLE_LABEL` in `sims/flashsale/ui/src`, and its roles to `canConnect` | 2 | Task 2 adds any that are missing, with `{}` hints |
| B13 | P2b updates Go `TestListPresetsAndIDsOfKind` to 8 presets | 12 | Task 12 sets it to 10 either way |
| B14 | `CheckFacts` is unchanged by P2b, or changed only additively | 5 | Task 5 adds `owners` beside P2b's fields |

**Sequencing with P2d:** P2d (modelled Kubernetes) also edits `schema/src/flashsale/design.rs` and the sim crate's `validate.rs`, `model.rs` and `metrics.rs`. Never run a P2c lane-A task while a P2d task edits those files. Interleave whole tasks.

## Design decisions this plan fixes

**D1. Edge chains.**

- **Kinds.** The edge kinds are `cdn`, `bot_filter`, `rate_limiter`, `waiting_room` and `lottery`. The sources are `buyers` and `bots`.
- **Links:**
  - every source and every edge box has **exactly one** `http` link;
  - a source or edge box links to another edge box, a `load_balancer` or a `checkout`;
  - a `load_balancer` still links only to load balancers and checkouts, so an edge box can never sit behind an LB.
- **Chains.** Following the links from a source gives its chain: the edge hops in path order, then its **core front** (`Target`).
- **Limits:**
  - a design holds **at most one box of each edge kind**, and at most one `bots` box;
  - every edge box must lie on a source's chain;
  - two sources may share edge boxes.
- **`Topology.front`** stays the buyers' core front. P2a/P2b code that reads it keeps working.
- *Ponytail:* one box per edge kind keeps per-identity edge state at one slot per kind. Lift the limit with per-box identity tables if a design ever needs two rooms.

**D2. Identities and owners.**

- An **identity** is a buyer id in the model's `buyers` slab.
  - Humans are `0..count`.
  - Bot `b`'s account `k` is `count + b·accounts_per_bot + k`.
- **Owner:**
  - a human owns itself;
  - every account of bot `b` is owned by `count + b·accounts_per_bot`, the bot's first account.
- **Rank:** bot accounts rank `u32::MAX`.
- **Per-account state.** Idempotency keys, per-user limit enforcement, room admission and lottery tokens are all keyed by identity (account). The truth checks group by owner (D14).

**D3. Edge pipeline.**

- **State.** `Attempt` gains `hop: u8` and `tgen: u32`.
- **Send.** `send` sets `sent_ns`, schedules `ClientTimeout{attempt, tgen}` and calls `edge_next`.
- **Walking the chain.** `edge_next` visits hop `attempt.hop` of the attempt's chain through that box's handler. The handler returns one of:

  | Answer | Effect |
  |---|---|
  | `Pass{after_ns}` | Continue inline when `after_ns == 0`; otherwise schedule `EdgeNext{attempt}` |
  | `Held` | The box keeps the attempt. It later calls `release(ctx, a)` or `edge_reject(ctx, a, outcome)` |
  | `Reject(Outcome)` | Answer the client from the edge with `edge_reject` |

  After the last hop, the attempt routes to the chain's core front (the P2a `route` + thread queue).
- **Holding:**
  - `Held` bumps `tgen`, which cancels the pending client timeout and refresh;
  - `release` increments `hop`, resets `sent_ns` to now, schedules a fresh `ClientTimeout` and continues;
  - client latency therefore excludes the room and draw waits, which the edge box records itself.
- **Edge rejects.** `edge_reject` emits `Rejected{reason}` (box = the edge box), counts the edge box's outcome and calls `client_result`. It never touches replica or LB in-flight counters.
- **Checkout-side rejects** happen in `thread_granted`, before the idempotency hook, and answer through `respond`:
  - `reject_before_start` → `NotStarted`;
  - a `verify_at_checkout` failure → `Blocked`.

**D4. Outcomes and client reactions.** `Outcome` gains `Throttled { retry_after_ms: u32 }` (0 means no header), `Blocked`, `NotSelected`, `NotStarted` and `Entered`. Human primary chain (`next_try`):

| Outcome | Reaction |
|---|---|
| `Ok`, `SoldOut`, `PaymentFailed`, `LimitExceeded`, `Blocked`, `NotSelected` | The chain ends |
| `Error`, client timeout, `NotStarted`, `Throttled{0}` | Retry after the planned backoff `retry_backoff_ns[tries−1]`, while `tries < max_attempts` |
| `Throttled{ms > 0}` | Retry after exactly `ms` (the planned draw is skipped, not shifted), while `tries < max_attempts` |
| `Entered` | Wait. `TokenNotify` restarts the chain with `tries = 1` |

- **Patience.** When `patience_ms` is set and a retry would start after `first_send + patience`, the buyer abandons instead: `Rejected{Abandoned}`, `abandoned_total{box=<buyers>}`.
- **Bots** never take this path (D7).

**D5. Sale start and clock skew.**

- **Input.** `scenario.sale = { start_ms, clock_skew_max_ms }`.
- **Times.** In `buyer_schedule`, for buyer `i`, with `t = arrive_ns + think`:
  - `skew = (r.next_u64() % (2·M + 1)) as i64 − M`, where `M` = `clock_skew_max_ms`·10^6 and `r = trait_rng(seed, i, TAG_CLOCK)`. Positive means the client clock runs ahead;
  - `honest = max(t, start)`;
  - `send_ns = max(t, start − skew)`, saturating at 0.
- **Rank** is by `(honest, buyer)`: the order the buyers would have had with true clocks.
- **Arrival order.** The model sorts its arrival list by `(send_ns, buyer)`, no longer by rank.
- **No sale:** `send_ns = t` and the rank is by `(t, buyer)`. The schedule is bit-identical to P2a.
- **Enforcement.** `CheckoutConfig.reject_before_start: bool`. When true, a request reaching a thread before `start` gets `NotStarted` (retryable). When false, early clocks buy early: the Flipkart lesson.
- **Bots** ignore the countdown and fire at their own arrival times.

**D6. Buyer storms.**

- **`Backoff::DecorrelatedJitter { base_ms, cap_ms }`:** `sleep = min(cap, base + r % (max(base, 3·prev) − base + 1))`, in ns, with `prev` the previous sleep (`base` for the first). `backoff_ns` gains a `prev_ns: u64` parameter, which every other variant ignores. Callers pass:
  - `buyer_schedule`: the previous entry;
  - checkout retries: `Attempt.last_backoff_ns`.
- **`BuyersSpec.refresh = { after_ms, max }`:** when a primary attempt has no answer `after_ms` after it was sent (gated by `tgen`), the buyer sends a one-shot attempt with the **same key**, like a double click, while `refreshes < max`. Counted in `refreshes_total{box=<buyers>}`.
- **`BuyersSpec.patience_ms`:** see D4. Rooms enforce it too (D10).

**D7. Bots.**

- **Schedule.** `bot_schedule(scenario, seed)` draws each bot's arrival from stream `bots/arrivals` with `bots.arrival` (D1 of P2a), in bot order. Bot `b` owns stream `bot/{b}` for its `gap` draws.
- **Loop.** A bot works through its accounts in order, starting at its arrival. Each send is a new attempt for the current account, and the bot reacts to the answer:

  | Answer | Next step |
  |---|---|
  | `Ok`, `LimitExceeded`, `Entered` | Next account after `gap` |
  | `SoldOut`, `NotSelected` | The bot stops |
  | `Blocked` | `adapt` → next account after `gap`; otherwise retry the same account |
  | Anything else (`Error`, timeout, `NotStarted`, `Throttled{ms}`) | Retry the same account after `max(gap, ms)` |

  - "Retry the same account" is limited to `attempts_per_account` tries per account; then the bot moves to the next account.
  - The bot stops when its accounts run out.
  - A lottery winner account resumes through `TokenNotify`.
- **No human behaviours.** Bots never double-click, refresh or abandon. They use `buyers.timeout_ms` as their client timeout.

**D8. Bot filter.**

- **Flagging.** Per identity, `trait_rng(seed, id, TAG_SCREEN)` draws, in this order: `screen_u`, `act_u`, then a `solve_time` sample. The identity is flagged when `screen_u < (bot ? detect_prob : false_positive_prob)`.
  - *Ponytail:* a score threshold is expressed as its (detect, false-positive) operating point. Add score distributions if two thresholds must be compared on one ROC curve.
- **Unflagged** identities, and identities that already cleared a challenge, get `Pass{inspect}`.
- **Flagged** identities get the configured action:

  | Action | Human | Bot |
  |---|---|---|
  | `deny` | `Reject(Blocked)` | `Reject(Blocked)` |
  | `tarpit` | `Pass{inspect + delay_ms}` | `Pass{inspect + delay_ms}` |
  | `challenge` | Abandons (`Reject(Blocked)`, `abandoned_total{box}`) when `act_u < abandon_prob`; otherwise clears and gets `Pass{inspect + solve}` | Clears when `act_u < bots.solve_prob`, else `Reject(Blocked)` |

**D9. Rate limiter.** One decision per visit, keyed by the identity (`per_client`), by a round-robin instance (`per_instance`), or by 0 (`global`). All values are integer ns, with `I = ⌈10^9 / rate_per_s⌉`.

| Algorithm | Rule |
|---|---|
| `token_bucket` | Capacity `max(burst, 1)` tokens, starting full, refilled at `rate_per_s`. State: tokens·10^9 and the last refill time (saturating). A request takes one token or gets `Throttled` |
| `leaky_bucket` (nginx `limit_req`) | `delay = tat.saturating_sub(now)`. `delay > burst·I` → `Throttled`; else `tat = max(tat, now) + I` and `Pass{delay}` |
| `fixed_window` | Window `⌊now / W⌋`, limit `L = rate_per_s·window_ms / 1000`. Admit while the count is below `L`. This gives the 2× boundary burst |
| `sliding_window` | Estimate `prev·(W − e) / W + cur`, with `e` the time into the window. Admit while the estimate is below `L` |

- **Backend.** With a `ratelimit_backend` link, every decision costs `backend_rtt`, plus fault latency (a pause waits until it ends). While the backend is down:
  - `fail_open` → `Pass{0}`;
  - `fail_closed` → `Throttled`.
  Each decision made while the backend is down counts `backend_errors_total{box}`.
  - *Ponytail:* the backend's own load from limiter calls is not modelled. Add it when the `cache_kv` box models per-op CPU.
- **429s.** A throttled request gets `Throttled{retry_after_ms.unwrap_or(0)}`.

**D10. Waiting room.**

- **Opening.** `open = sale.start_ms` (0 without a sale). The budget is `allowed(now) = outflow_per_s·(now − open) / 10^9` (0 before `open`). An admission needs `admitted < allowed(now)` and the `max_active` check below.
- **Modes:**

  | Mode | Admission |
  |---|---|
  | `fifo` | Server queue (push). `RoomTick` every `⌈10^9/outflow⌉` ns from `open`, while the queue is non-empty, admits from the head while the conditions hold |
  | `shuffled_prequeue` | Like `fifo`. At `RoomOpen` (time `open`), the queue built before `open` is Fisher–Yates shuffled with `box/{id}/room` (`j = r % (i+1)`). Later arrivals append. Needs `scenario.sale` |
  | `fair_timestamp` | Stateless signed cookie. Each identity gets a sequence number at its first visit. Clients poll (`RoomPoll`) every `poll_ms` from entry, and a poll admits when `seq < allowed(now)` and `max_active` allows |
  | `random` | Shopify-2016 random polling. A poll admits when `admitted < allowed(now)` and `max_active` allows: whoever polls first after a slot accrues wins |

- **`max_active` with stale global state.** Identity `id` uses datacenter `d = id % datacenters`. `RoomSync` copies the true active count into `synced` every `sync_ms`, and resets each `local[d]`. DC `d` admits only while `synced + local[d] < max_active`. With more than one DC this overshoots; the overshoot is reported as gauge `overshoot{box} = max(0, active − max_active)`.
- **Sessions:**
  - admission sets the identity's `admitted_ns`, raises `active`, schedules `SessionExpire` at `+session_ms`, and releases every held attempt of that identity;
  - a visit inside the session passes;
  - after expiry, the identity re-queues with a new `seq` and counts `sessions_expired_total{box}`;
  - `active` drops once, at expiry or at the identity's final outcome.
- **Patience.** With `patience_ms`, a held attempt still waiting at entry + patience abandons. Queue entries are skipped lazily.
- **Verification.** `verify_at_checkout: true` → an attempt reaching a checkout thread without a valid session gets `Blocked`.

**D11. Lottery.**

- **Entries.** The entry window is `[0, entry_window_ms)`. During it, a visit without a token adds an entry (with `dedupe`, at most one per identity) and gets `Entered`.
- **Draw.** `LotteryDraw` at the window's end runs a partial Fisher–Yates over the entries with `box/{id}/lottery` (`j = i + r % (n − i)`) for `min(tokens, n)` winners.
  - Each winner without a token gets one (`issued_ns` = now) and a `TokenNotify` at `+notify`, sampled from `trait_rng(seed, id, TAG_NOTIFY)`.
  - A duplicate win is wasted.
  - Counters: `tokens_issued_total{box,who}`, `losers_total{box}`.
- **Later visits:**

  | Visit | Answer |
  |---|---|
  | Valid token (`now < issued + token_ttl_ms`) | `Pass{0}` |
  | Expired token | `Reject(Blocked)` (outcome label `token_expired`) |
  | No token, after the draw | `Reject(NotSelected)` |

- **Verification.** `verify_at_checkout: true` → a checkout thread rejects an identity without a valid token with `Blocked`.

**D12. CDN.**

- **What goes through it.** Only a human's first primary attempt fetches the product page. Every other attempt, and every bot attempt, gets `Pass{edge_time}`.
- **The page** is one cache object with `expires`, `stale_until`, `has_copy` and a collapsing leader, plus an origin with `origin_concurrency` FIFO servers taking `origin_time` each.
- **Cacheable visits:**

  | State | Answer |
  |---|---|
  | `now < expires` | Hit |
  | Inside grace, `swr: async` | Stale pass; starts a background fetch if none runs |
  | Inside grace, `swr: naive` | The first visitor fetches and waits; the others get stale passes |
  | Otherwise | Miss: with `collapsing` and a fetch in flight, join its waiters (`collapsed`); else start a fetch and wait |

  A fetch completion sets `expires = now + ttl` and `stale_until = expires + stale`, then releases its waiters after `edge_time`.
- **`cacheable: false`:**
  - with `collapsing && !hit_for_miss`, waiters queue behind the fetch in flight, and each completion serves one waiter, which then starts the next fetch: the **convoy**;
  - otherwise every visit fetches on its own.

**D13. Fault timeline.**

- **Shape.** `Scenario.faults: Vec<Fault>`, `Fault { at_ms, role, kind, duration_ms?, latency_ms?, jitter_ms? }`, exactly A11.
- **Targets.** A fault targets the `to` box of every link with `role`. `http` cannot be faulted, because its targets are ambiguous.
- **Events.** `init` schedules `FaultStart{i}` at `at_ms` and, when the fault has an end, `FaultEnd{i}`.
- **Effects** (P2c implements these rows of `FAULT_TABLE`):

  | Role → target | `latency` | `down` / `kill` | `pause` | `restart` | `failover` |
  |---|---|---|---|---|---|
  | `stock_store` → postgres (+ P2b stores, B7) | Each statement's service time gets `latency ± jitter` | Abort every live txn (`connection_lost`); refuse connects with `unavailable` until the end | Statements submitted in the pause start at its end. Completions landing inside are pushed back by the pause length | `kill` with downtime `duration_ms` (absent → 0) | B8 only |
  | `payment_provider` → payment | Each call's latency gets `latency ± jitter` | Calls start → immediate failure (restore path). Replies of calls in flight at the kill are lost: they take the deadline path at their reply time | The reply comes no earlier than the pause end | As left | — |
  | `ratelimit_backend` → `cache_kv` | Added to `backend_rtt` | Decisions use `on_backend_down` | Decisions wait until the pause end | As left | — |

- **Durations.** `kill` without `duration_ms` lasts until the run ends.
- **Jitter.** `jitter ∈ [−j, +j]` is drawn from stream `fault/{i}`, clamped at ≥ 0.
- **Draw order.** The payment box draws its outcome and latency **before** fault effects apply, so a fault never shifts the box stream.
- **Error codes.** `unavailable` and `connection_lost` both count as `errors_total{code="unavailable"}`. Each takes the P2a error path, with a ≥ 1 ms backoff floor, as `too_many_clients` has.
- *Ponytail:* a statement that starts before a pause and finishes after it is not delayed. Track in-service intervals if a test needs exact SIGSTOP semantics.

**D14. Checks with bots.** `CheckFacts` gains `owners: Vec<u32>` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`; empty means every buyer owns itself).

- **`per_user_limit`** groups confirmed orders by `(owner, sku)`.
- **`fairness`** is unchanged in code. Bot accounts carry rank `u32::MAX`, so a bot winner counts as a winner outside the first `stock` arrivals.
- Real mode passes `owners: Vec::new()`. Model output for designs without bots is unchanged.

**D15. Metric IDs** (registered once in `init`; recorded only by the boxes that exist):

| Box | IDs |
|---|---|
| buyers, bots | `requests_total{box,outcome}` with outcomes += `throttled`, `blocked`, `not_selected`, `not_started`, `entered`; `abandoned_total{box}`; `refreshes_total{box}` (buyers) |
| checkout | `requests_total{box,outcome}` += `blocked`, `not_started`; `errors_total{box,code}` += `unavailable` |
| cdn | `requests_total{box,outcome}` ∈ `hit`, `stale`, `miss`, `collapsed`, `pass`; `origin_fetches_total{box}`; `queue_depth{box}` (origin queue) |
| bot_filter | `requests_total{box,outcome}` ∈ `pass`, `deny`, `challenge`, `tarpit`; `blocked_total{box,who}` (`who` ∈ `human`, `bot`); `abandoned_total{box}` |
| rate_limiter | `requests_total{box,outcome}` ∈ `allowed`, `delayed`, `throttled`; `backend_errors_total{box}`; `delay_ns{box}` |
| waiting_room | `queue_depth{box}`; `active_sessions{box}`; `overshoot{box}`; `admitted_total{box}`; `sessions_expired_total{box}`; `wait_ns{box}` |
| lottery | `requests_total{box,outcome}` ∈ `entered`, `pass`, `not_selected`, `token_expired`; `entries_total{box}`; `tokens_issued_total{box,who}`; `losers_total{box}` |
| per SKU | `bot_orders_confirmed_total{sku}` |
| faults | `fault_active{kind,role}` (gauge 1 at start, 0 at end) |

**D16. Determinism.**

- **New streams:** `bots/arrivals`, `bot/{b}`, `box/{id}/{cdn|filter|limiter|room|lottery}`, `fault/{i}`.
- **Identity traits:**

  ```rust
  pub(crate) fn trait_rng(seed: Seed, identity: u32, tag: u64) -> Xoshiro256PlusPlus // seed_from_u64(splitmix64(seed.0 ^ splitmix64((tag << 32) | identity)))
  ```

  The tags are constants: `TAG_CLOCK = 1`, `TAG_SCREEN = 2`, `TAG_NOTIFY = 3`. No allocation, and the result is independent of the design.
- **Event trace keys.** New `Event` variants are appended after P2b's last variant (call its index `K`), in this order, with trace key `(kind index, entity id, gen or 0)`:

  | Index | Variant |
  |---|---|
  | K+1 | `Refresh{attempt,tgen}` |
  | K+2 | `Abandon{attempt,tgen}` |
  | K+3 | `EdgeNext{attempt}` |
  | K+4 | `BotNext{bot}` |
  | K+5 | `RoomOpen{edge}` |
  | K+6 | `RoomTick{edge}` |
  | K+7 | `RoomPoll{attempt,tgen}` |
  | K+8 | `RoomSync{edge}` |
  | K+9 | `SessionExpire{identity,gen}` |
  | K+10 | `LotteryDraw{edge}` |
  | K+11 | `TokenNotify{identity}` |
  | K+12 | `OriginDone{edge,fetch}` |
  | K+13 | `FaultStart{fault}` |
  | K+14 | `FaultEnd{fault}` |

  `ClientTimeout` becomes `{attempt, tgen}` with key `(2, attempt, tgen)`. That is identical to P2a while `tgen` is 0.

**D17. Caps (validation):**

- **Identities.** `buyers.count + bots.count·accounts_per_bot ≤ 5_000_000`.
- **Accounts per bot:** `accounts_per_bot ≤ 1_000`. **Attempts per account:** `attempts_per_account ≤ 10`.
- **Attempt budget.** `count·(max_attempts·(1 + lottery) + 1 + refresh.max) + accounts·attempts_per_account ≤ 20_000_000`, where `lottery` is 1 when the design has one.
- **Faults.** At most 100 faults; `at_ms`, `duration_ms` ≤ 86_400_000 (Go's `maxMS`).
- **Rates.** `rate_per_s`, `outflow_per_s` ∈ 1..=1_000_000; `instances` ∈ 1..=1024; `datacenters` ∈ 1..=64.
- **Timing.** `poll_ms ≥ 100`; `clock_skew_max_ms ≤ 3_600_000`; `refresh.max ≤ 10`.

## File Structure

```
schema/src/flashsale/
  mod.rs            re-exports, `pub(crate) fn is_false` (moved from output.rs), tests
  design.rs         + BoxConfig::{Bots, Cdn, BotFilter, RateLimiter, WaitingRoom, Lottery}, Role::RatelimitBackend,
                    Backoff::DecorrelatedJitter, CheckoutConfig.reject_before_start
  edge.rs           NEW: CdnConfig, Swr, BotFilterConfig, FilterAction, RateLimiterConfig, RateAlgorithm, RateScope,
                    BackendDown, WaitingRoomConfig, RoomMode, LotteryConfig
  scenario.rs       + Scenario.{sale, bots, faults}, BuyersSpec.{refresh, patience_ms}; SaleSpec, Refresh, BotsSpec, Fault, FaultKind
  output.rs         + AbortReason::{Unavailable, ConnectionLost}, RejectReason::{Throttled, Blocked, NotSelected, NotStarted, Abandoned}
sims/flashsale/model/src/
  validate.rs       edge chains, roles, single kinds, value checks, FAULT_TABLE, fault validation, caps
  traffic.rs        NEW: trait_rng + tags, bot_schedule, PlannedBot, the sale/skew rule used by buyer_schedule
  edge/mod.rs       NEW: EdgeStep, EdgeState (one optional box per kind), dispatch
  edge/limiter.rs   NEW  edge/filter.rs NEW  edge/room.rs NEW  edge/lottery.rs NEW  edge/cdn.rs NEW
  faults.rs         NEW: fault state per target box, FaultStart/FaultEnd handling, effect queries
  model.rs, entities.rs, metrics.rs, postgres.rs, checks.rs, truth.rs, real.rs, lib.rs   (modified)
sims/flashsale/model/tests/
  validate.rs (+), buyers.rs (+), bots.rs, edge_limiter.rs, edge_filter.rs, edge_room.rs, edge_lottery.rs,
  edge_cdn.rs, faults.rs, edge_presets.rs (NEW), conformance.rs (+), perf.rs (+), common/mod.rs (+ edge_design)
testdata/flashsale/presets/09-waiting-room.json, 10-lottery.json                                  NEW
testdata/flashsale/scenarios/{kylie-2016-mini,snkrs-draw-mini,flipkart-2014-mini,alibaba-2012-faults}.json NEW
testdata/conformance/flashsale-edge.json  testdata/goldens/flashsale-traffic-edge.json            NEW
sims/flashsale/ui/src/{catalogue,roles,hints}.ts, test/{catalogue,roles}.test.ts, test/validation-vectors.json
packages/schema-ts/src/index.ts, test/types.test.ts; generated schema + generated.ts (via make schema)
sims/flashsale/content/boxes/{cdn,bot_filter,rate_limiter,waiting_room,lottery,bots,buyers}.mdx (Settings sections)
cli/internal/flashsale/design_test.go
```

---

### Task 1: Schema types for edge, bots, buyer behaviours and faults

**Files:**
- Create: `schema/src/flashsale/edge.rs`
- Modify: `schema/src/flashsale/{design.rs,scenario.rs,output.rs,mod.rs}`; `sims/flashsale/model/src/{validate.rs,model.rs}` (compile-keeping arms and guards only)

**Interfaces:**
- Consumes: the landed schema (P2a + P2b), B1.
- Produces (exact types; every struct is `Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq` with `deny_unknown_fields`; `#[opt]` means `#[serde(default, skip_serializing_if = "Option::is_none")]`):

```rust
// design.rs
BoxConfig += Bots {}, Cdn(CdnConfig), BotFilter(BotFilterConfig), RateLimiter(RateLimiterConfig),
             WaitingRoom(WaitingRoomConfig), Lottery(LotteryConfig)        // kind tags: bots, cdn, bot_filter, rate_limiter, waiting_room, lottery
Role += RatelimitBackend                                                    // "ratelimit_backend" (skip if P2b added it, B1)
Backoff += DecorrelatedJitter { base_ms: u32, cap_ms: u32 }
CheckoutConfig += #[serde(default, skip_serializing_if = "is_false")] pub reject_before_start: bool
// edge.rs
pub struct CdnConfig { pub edge_time: Dist, pub ttl_ms: u32, pub stale_ms: u32, pub swr: Swr, pub collapsing: bool,
    pub cacheable: bool, pub hit_for_miss: bool, pub origin_time: Dist, pub origin_concurrency: u32 }
pub enum Swr { None, Naive, Async }                                         // snake_case strings
pub struct BotFilterConfig { pub inspect_time: Dist, pub detect_prob: f64, pub false_positive_prob: f64, pub action: FilterAction }
#[serde(tag = "kind")] pub enum FilterAction { Deny {}, Challenge { abandon_prob: f64, solve_time: Dist }, Tarpit { delay_ms: u32 } }
pub struct RateLimiterConfig { pub algorithm: RateAlgorithm, pub rate_per_s: u32, pub burst: u32, pub window_ms: u32,
    pub scope: RateScope, pub on_backend_down: BackendDown, pub backend_rtt: Dist, #[opt] pub retry_after_ms: Option<u32> }
pub enum RateAlgorithm { TokenBucket, LeakyBucket, FixedWindow, SlidingWindow }
#[serde(tag = "kind")] pub enum RateScope { Global {}, PerInstance { instances: u32 }, PerClient {} }
pub enum BackendDown { FailOpen, FailClosed }
pub struct WaitingRoomConfig { pub mode: RoomMode, pub outflow_per_s: u32, #[opt] pub max_active: Option<u32>, pub session_ms: u32,
    pub poll_ms: u32, pub datacenters: u32, pub sync_ms: u32, pub verify_at_checkout: bool }
pub enum RoomMode { Fifo, Random, FairTimestamp, ShuffledPrequeue }
pub struct LotteryConfig { pub entry_window_ms: u32, pub tokens: u32, pub dedupe: bool, pub token_ttl_ms: u32, pub notify: Dist,
    pub verify_at_checkout: bool }
// scenario.rs
Scenario += #[opt] pub sale: Option<SaleSpec>, #[opt] pub bots: Option<BotsSpec>,
            #[serde(default, skip_serializing_if = "Vec::is_empty")] pub faults: Vec<Fault>
BuyersSpec += #[opt] pub refresh: Option<Refresh>, #[opt] pub patience_ms: Option<u32>
pub struct SaleSpec { pub start_ms: u32, pub clock_skew_max_ms: u32 }
pub struct Refresh { pub after_ms: u32, pub max: u32 }
pub struct BotsSpec { pub count: u32, pub accounts_per_bot: u32, pub arrival: Arrival, pub attempts_per_account: u32,
    pub gap: Dist, pub solve_prob: f64, pub adapt: bool }
pub struct Fault { pub at_ms: u64, pub role: Role, pub kind: FaultKind, #[opt] pub duration_ms: Option<u64>,
    #[opt] pub latency_ms: Option<u32>, #[opt] pub jitter_ms: Option<u32> }   // A11, field order as Go
pub enum FaultKind { Latency, Down, Pause, Kill, Restart, Failover }
// output.rs
AbortReason += Unavailable, ConnectionLost
RejectReason += Throttled, Blocked, NotSelected, NotStarted, Abandoned
```

  - Field-less unit enums (`Swr`, `RateAlgorithm`, `BackendDown`, `RoomMode`, `FaultKind`) derive `Copy, Eq` (P2a-14).
  - **Sim crate (compile only):**
    - `validate.rs`: `Kind` gains the six kinds with their names, and `role_name` gains `ratelimit_backend`.
    - A guard runs first in `validate`: any new box kind returns `"{id}: kind {name} is not modelled yet"`; `sale`, `bots`, `faults`, `refresh`, `patience_ms`, `reject_before_start: true` or `decorrelated_jitter` return `"scenario: {field} is not modelled yet"` (or `{id}: …`). Task 3 replaces the guard.
    - `backoff_ns`: the new arm returns the full-jitter value. It is unreachable behind the guard; Task 4 replaces it.

- [ ] **Step 1: Write the failing tests** in `schema/src/flashsale/mod.rs`'s test module:

```rust
const EDGE_SHAPE: &str = /* a FlashSaleParams with: buyers, bots, cdn, bot_filter (challenge), rate_limiter (per_instance,
   retry_after_ms 1000), waiting_room (max_active 400), lottery, lb, checkout (reject_before_start true), postgres, payment,
   cache_kv (B1, minimal valid config); links incl. {"from":"limiter","to":"kv","role":"ratelimit_backend"};
   scenario with sale, bots, refresh, patience_ms, buyers.retry decorrelated_jitter and faults:
   [{"at_ms":500,"role":"stock_store","kind":"pause","duration_ms":1000},
    {"at_ms":0,"role":"payment_provider","kind":"latency","duration_ms":100,"latency_ms":50,"jitter_ms":10}] */;
#[test] fn edge_params_round_trip_exactly() { /* from_str(EDGE_SHAPE) then to_value == the parsed input Value */ }
#[test] fn p2a_shapes_serialize_without_new_keys() {
    // PRESET_SHAPE parses; to_value has no "sale", "bots", "faults", "refresh", "patience_ms", "reject_before_start" keys
}
#[test] fn fault_shape_matches_a11() {
    let j = r#"{"at_ms":500,"role":"stock_store","kind":"pause","duration_ms":1000}"#;
    assert_eq!(serde_json::to_string(&serde_json::from_str::<Fault>(j).unwrap()).unwrap(), j);
    for k in ["latency","down","pause","kill","restart","failover"] { /* parses as FaultKind */ }
    assert!(serde_json::from_str::<Fault>(r#"{"at_ms":1,"role":"http","kind":"nope"}"#).is_err());
}
#[test] fn new_variant_wire_names() {
    // RejectReason::NotStarted → "not_started"; AbortReason::ConnectionLost → "connection_lost";
    // Backoff::DecorrelatedJitter{base_ms:1,cap_ms:2} → {"kind":"decorrelated_jitter","base_ms":1,"cap_ms":2};
    // FilterAction::Deny{} → {"kind":"deny"}; RateScope::PerClient{} → {"kind":"per_client"}
}
```

  Extend `unknown_fields_rejected_everywhere` with one `cases` row per new object: every new box, `/scenario/sale`, `/scenario/bots`, `/scenario/bots/arrival`, `/scenario/faults/0`, `/scenario/buyers/refresh`, each `FilterAction` and `RateScope` variant, and the decorrelated backoff.

- [ ] **Step 2: Run** `cargo test -p failcraft-schema`. Expected: FAIL (types missing).
- [ ] **Step 3: Implement** the types, the re-exports in `mod.rs` and the sim-crate guard. Add `#[test] fn p2c_inputs_wait_for_their_tasks` to `sims/flashsale/model/tests/validate.rs`. It asserts that `base_design()` plus a `waiting_room` box gives `"room: kind waiting_room is not modelled yet"`, and that `base_scenario()` plus `faults: [..]` gives `"scenario: faults is not modelled yet"`. Task 3 deletes this test.
- [ ] **Step 4: Run** `cargo test -p failcraft-schema && cargo test -p failcraft-sim-flashsale --test validate && cargo build --workspace && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS. The golden test passing unchanged proves the schema additions are wire-neutral.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: JSON Schema + TS types, UI mirrors, box reference docs

**Files:**
- Modify:
  - `packages/schema-ts/src/index.ts`, `packages/schema-ts/test/types.test.ts`
  - `sims/flashsale/ui/src/{catalogue.ts,roles.ts,hints.ts}`, `sims/flashsale/ui/test/{catalogue.test.ts,roles.test.ts}`
  - `sims/flashsale/content/boxes/{cdn,bot_filter,rate_limiter,waiting_room,lottery,bots,buyers}.mdx` (the "Settings" sections only)
- Generated (via `make schema`): `schema/generated/flashsale-params.schema.json`, `schema/generated/flashsale-summary.schema.json`, `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Consumes: the Task 1 types; Task 3's `ROLE_TABLE` row set, fixed here: the rows below are the contract both tasks implement.
- Produces:
  - **TS exports:** `@failcraft/schema-ts` exports `CdnConfig, Swr, BotFilterConfig, FilterAction, RateLimiterConfig, RateAlgorithm, RateScope, BackendDown, WaitingRoomConfig, RoomMode, LotteryConfig, SaleSpec, Refresh, BotsSpec, Fault, FaultKind`. Drop and report any the generator does not emit.
  - **`CATALOGUE`:** `KindMeta.category` gains `"Edge"`. New entries, all with `single: true`:

    | Kind | Label | Icon | Category |
    |---|---|---|---|
    | `bots` | Bots | `X` | Traffic |
    | `cdn` | CDN | `E` | Edge |
    | `bot_filter` | Bot filter | `F` | Edge |
    | `rate_limiter` | Rate limiter | `R` | Edge |
    | `waiting_room` | Waiting room | `W` | Edge |
    | `lottery` | Lottery | `T` | Edge |

  - **`BOX_HINTS`:** `{}` for each new kind (P3b fills them).
  - **`ROLE_LABEL.ratelimit_backend`** = `"rate-limit backend"`.
  - **`ROLE_TABLE`** (mirrors Rust; rows appended after the existing ones, in this order):
    1. `buyers` → each of `cdn, bot_filter, rate_limiter, waiting_room, lottery` (`http`);
    2. `bots` → `load_balancer, checkout, cdn, bot_filter, rate_limiter, waiting_room, lottery` (`http`);
    3. for each edge kind E in `cdn, bot_filter, rate_limiter, waiting_room, lottery`, E → every other edge kind in that order, then `load_balancer`, then `checkout` (`http`);
    4. `rate_limiter` → `cache_kv` (`ratelimit_backend`).
  - **`canConnect`:**
    - "already has an HTTP link" applies to every single-http kind: `buyers`, `bots` and the five edge kinds;
    - a second `ratelimit_backend` link gives `` `${from} already has a rate-limit backend (${existing.to}).` ``.

- [ ] **Step 1: Write the failing tests.**
  - `packages/schema-ts/test/types.test.ts`, test `flashsale edge and fault types`:

    ```ts
    expectTypeOf<Fault["kind"]>().toEqualTypeOf<"latency"|"down"|"pause"|"kill"|"restart"|"failover">();
    expectTypeOf<RoomMode>().toEqualTypeOf<"fifo"|"random"|"fair_timestamp"|"shuffled_prequeue">();
    expectTypeOf<NonNullable<Scenario["sale"]>["clock_skew_max_ms"]>().toEqualTypeOf<number>();
    ```

  - `roles.test.ts`:
    - update the `canConnect explains a disallowed link` expectation to `"Buyers can't connect to Postgres. Buyers connects to: Load balancer, Checkout, CDN, Bot filter, Rate limiter, Waiting room, Lottery."`;
    - add test `edge links`:
      - `canConnect(d, "buyers", "room")` is `{ ok: true, role: "http" }` on a design holding a `waiting_room` "room";
      - `canConnect(d, "lb", "room").ok` is `false`, with a reason containing `"Load balancer connects to: Load balancer, Checkout."`;
      - `inferRole("rate_limiter", "cache_kv")` is `"ratelimit_backend"`;
      - a second http link from "room" gives `"room already has an HTTP link (lb)."`.
  - `catalogue.test.ts`: assert `CATALOGUE.waiting_room` equals `{label:"Waiting room",icon:"W",category:"Edge",single:true}`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH make schema && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: FAIL (exports missing). Then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck`. Expected: FAIL (`CATALOGUE` and `BOX_HINTS` are missing the new kinds).
- [ ] **Step 3: Implement** the exports, catalogue, hints and roles.
  - If `gen.mjs` throws `conflicting $defs.<X>`, make the definitions byte-identical. Never rename them.
  - Rewrite the "Settings" section of each listed MDX page from its "Planned:" prose to the exact field names of Task 1, one bullet per field with its unit. This is the README contract for landed boxes. `buyers.mdx` gains `refresh`, `patience_ms`, `decorrelated_jitter` and the scenario's `sale`. `bots.mdx` gets the `BotsSpec` fields.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test -- content`. Expected: all exit 0. The UI suite still runs the existing wasm build; do **not** rebuild wasm in this task.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Validation — edge chains, roles, value checks, faults, caps

**Files:**
- Modify: `sims/flashsale/model/src/validate.rs`, `sims/flashsale/model/src/lib.rs` (re-exports), `sims/flashsale/model/tests/validate.rs`, `sims/flashsale/model/tests/common/mod.rs`

**Interfaces:**
- Consumes: Task 1 types; D1, D13, D17; B1, B3, B7–B9.
- Produces:

```rust
pub enum EdgeCfg { Cdn(CdnConfig), BotFilter(BotFilterConfig), RateLimiter(RateLimiterConfig), WaitingRoom(WaitingRoomConfig), Lottery(LotteryConfig) }
pub struct EdgeTopo { pub box_ix: usize, pub cfg: EdgeCfg, /** box ix of the ratelimit_backend target */ pub backend: Option<usize> }
pub struct Chain { /** indexes into Topology::edges, path order */ pub hops: Vec<usize>, pub core: Target }
pub struct FaultTopo { pub fault: Fault, /** box ixs, sorted */ pub targets: Vec<usize> }
Topology += pub edges: Vec<EdgeTopo>, pub chains: [Chain; 2] /* 0 buyers, 1 bots (empty hops, core = front, when no bots) */,
            pub bots: Option<usize>, pub faults: Vec<FaultTopo>   // `front` == chains[0].core
pub(crate) const FAULT_TABLE: &[(Role, Kind, &[FaultKind])]   // (stock_store, Postgres, [Latency, Down, Pause, Kill, Restart]),
    // (payment_provider, Payment, [Latency, Down, Pause, Kill, Restart]), (ratelimit_backend, CacheKv, [Latency, Down, Pause, Kill, Restart]);
    // + P2b store rows (B7), + Failover on replicated stores (B8), + queue_consumer rows (B9)
```

  - **Remove** Task 1's guard and its test.
  - **Rule order** (first error wins, so messages are stable):
    1. the existing structural rules;
    2. the edge-topology rules;
    3. the single-kind rules;
    4. the value checks per box;
    5. the scenario checks (P2a's, then sale, refresh, patience, bots);
    6. bots box ⇔ `scenario.bots`;
    7. the caps;
    8. the faults.
  - **Exact messages:**

    | Rule | Message |
    |---|---|
    | Source or edge box without exactly one http link | `"{id}: needs exactly one http link"` |
    | Second box of a single kind | `"design: at most one {kind} box"` |
    | Edge box on no chain | `"{id}: not reachable from buyers or bots"` |
    | Bots box without `scenario.bots` | `"design: a bots box needs scenario.bots"` |
    | `scenario.bots` without a bots box | `"scenario: bots needs a bots box"` |
    | Rate out of range | `"{id}: rate_per_s must be in 1..=1000000"` (same form for `outflow_per_s`, `instances`, `datacenters`) |
    | Window too small | `"{id}: window holds no request (rate_per_s × window_ms < 1000)"` (only for fixed and sliding windows) |
    | Zero `retry_after_ms` | `"{id}: retry_after_ms must be > 0"` |
    | Fast polling | `"{id}: poll_ms must be ≥ 100"` |
    | Pre-queue without a sale | `"{id}: shuffled_prequeue needs scenario.sale"` |
    | Zero field | `"{id}: {field} must be > 0"` (for `ttl_ms` when cacheable, `origin_concurrency`, `session_ms`, `sync_ms`, `entry_window_ms`, `tokens`, `token_ttl_ms`, `delay_ms`, `max_active` when set) |
    | Zero patience | `"scenario: buyers.patience_ms must be > 0"` |
    | Identity cap | `"scenario: buyers.count + bots.count × bots.accounts_per_bot must be ≤ 5000000"` |
    | Too many faults | `"scenario: at most 100 faults"` |
    | Fault on `http` | `"fault {i}: role http cannot be faulted"` |
    | Role absent from the design | `"fault {i}: role {r} has no target in this design"` |
    | Kind not allowed on the role | `"fault {i}: {kind} is not supported on role {r}"` |
    | Latency without `latency_ms` | `"fault {i}: latency needs latency_ms > 0"` |
    | Latency fields on another kind | `"fault {i}: latency_ms and jitter_ms are only for latency"` |
    | Missing duration | `"fault {i}: {kind} needs duration_ms > 0"` (latency, down, pause) |
    | Time cap | `"fault {i}: at_ms and duration_ms must be ≤ 86400000"` |
    | Overlap | `"fault {j}: overlaps fault {i} on role {r}"` (intervals `[at, at+duration)`; a `kill` without duration runs to infinity; `j > i`) |

  - **Probabilities** use the existing `prob` helper. **Dists** use `dist`.
  - **`tests/common/mod.rs`** gains `pub fn edge_design(edges: &[Value]) -> Value`. It is `base_design()` with `edges` inserted after `buyers`, chained `buyers → edges[0] → … → lb` in order (`lb` keeps its targets). Later tasks build their designs with it.
  - Until Tasks 4–11 wire them, valid P2c inputs run as no-ops. No task ships between them.

- [ ] **Step 1: Write the failing tests** in `tests/validate.rs`:

```rust
#[test] fn accepts_edge_chains() {
    // edge_design(&[cdn, bot_filter, rate_limiter, waiting_room, lottery]) + a bots box linked to "lb" and scenario.bots:
    // topo.chains[0].hops.len() == 5, chains[0].core == topo.front, chains[1].hops.is_empty(), topo.bots == Some(bots box ix)
}
#[test] fn rejects_invalid_edge_designs() {
    type Mutation = (&'static str, fn(&mut Value, &mut Value), &'static str);
    // one row per message in the table above, e.g. ("lb to edge", link lb→room, "lb: http link to room (waiting_room) not allowed"),
    // ("two rooms", …, "design: at most one waiting_room box"), ("rate 0", …, "limiter: rate_per_s must be in 1..=1000000"),
    // ("poll 1", …, "room: poll_ms must be ≥ 100"), ("orphan edge", …, "cdn: not reachable from buyers or bots"),
    // ("bots without spec", …, "design: a bots box needs scenario.bots"), ("window", fixed_window rate 1 window 500, "limiter: window holds no request (rate_per_s × window_ms < 1000)")
    // each: assert_eq!(validate(..).unwrap_err(), msg) — never a panic
}
#[test] fn rejects_invalid_faults() { /* one row per fault message above, against base_design()/preset 04 shape */ }
#[test] fn adjacent_faults_are_not_overlaps() { /* pause [1000,2000) then pause at 2000 on stock_store → Ok */ }
#[test] fn identity_cap_boundary() { /* count 4_999_500 + bots 1×500 → Ok; 4_999_501 + 1×500 → the cap message */ }
#[test] fn fault_targets_follow_links() { /* preset-04 shape: stock_store fault → targets == [ix of "pg"]; payment_provider → [ix of "pay"] */ }
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test validate`. Expected: FAIL.
- [ ] **Step 3: Implement** per the Interfaces block. The chain walk reuses the `http` adjacency already built for cycles: one step per hop, guarded by the cycle check that runs first.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS (the goldens unchanged).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Buyer behaviours — outcomes, decorrelated jitter, sale start and clock skew, refresh, patience

**Files:**
- Create: `sims/flashsale/model/src/traffic.rs` (`trait_rng`, tags; the sale/skew helper)
- Modify: `sims/flashsale/model/src/{model.rs,entities.rs,metrics.rs,lib.rs}`, `sims/flashsale/model/tests/buyers.rs`

**Interfaces:**
- Consumes: D4, D5, D6, D16; B4–B6; Task 3's validated scenario.
- Produces:
  - **Outcome and backoff:**

    ```rust
    pub enum Outcome { Ok, SoldOut, PaymentFailed, LimitExceeded, Error,
                       Throttled { retry_after_ms: u32 }, Blocked, NotSelected, NotStarted, Entered }  // Copy, Eq
    pub fn backoff_ns(b: &Backoff, retry_no: u32, prev_ns: u64, rng: &mut impl Rng) -> u64
    pub(crate) fn trait_rng(seed: Seed, identity: u32, tag: u64) -> Xoshiro256PlusPlus
    pub(crate) const TAG_CLOCK: u64 = 1; pub(crate) const TAG_SCREEN: u64 = 2; pub(crate) const TAG_NOTIFY: u64 = 3;
    ```

  - **`next_try(ctx, a, o: Outcome)`** replaces the `retryable: bool` parameter and implements D4. The client-timeout path passes a private `ClientTimedOut` marker.
  - **`pub(crate) fn retry_delay_ns(o: &Outcome, planned_ns: u64) -> u64`** returns `retry_after_ms·10^6` for `Throttled{ms > 0}` and `planned_ns` otherwise. `next_try` uses it.
  - **Events:** `Event::ClientTimeout{attempt, tgen}`, `Event::Refresh{attempt, tgen}`, `Event::Abandon{attempt, tgen}`. `Attempt` gains `tgen`, `last_backoff_ns`. `Buyer` gains `first_send_ns`, `refreshes`.
  - **Checkout:** in `thread_granted`, `reject_before_start` with `now < sale.start` → `respond(…, NotStarted)`.
  - **Metrics:**
    - `OUTCOMES` appends `throttled, blocked, not_selected, not_started, entered`, with the `timeout` index unchanged;
    - checkouts record `blocked` and `not_started`;
    - `abandoned_total{box}` and `refreshes_total{box}` on the buyers box.
  - **Counts.** `OutcomeCounts` gains `throttled, blocked, not_selected, not_started, entered, abandoned, refreshes`.
  - **Test accessor:** `pub fn first_order_ns(&self) -> Option<u64>`, the creation time of the earliest committed order.

- [ ] **Step 1: Write the failing tests** in `tests/buyers.rs`:

```rust
#[test] fn decorrelated_jitter_stays_in_bounds_and_grows() {
    // b = DecorrelatedJitter{base_ms:10, cap_ms:1000}; 200 chained draws from one Xoshiro: every s in [10ms, min(1000ms, 3·prev)]
    // (prev starts at 10 ms); max(s) > 100 ms; other variants ignore prev: backoff_ns(&Fixed{ms:5},1,999,&mut r) == 5_000_000
}
#[test] fn skew_moves_sends_not_ranks() {
    // flipkart-like scenario(2000, 100, 10_000) + sale{start_ms:10_000, clock_skew_max_ms:3000} vs the same with skew 0, seed 2a:
    // ranks identical buyer by buyer; ≥ 1 buyer with send_ns < 10e9; every |send − max(arrive+think, start)| ≤ 3e9
}
#[test] fn skew_clamps_at_zero_and_zero_skew_keeps_ranks() {
    // sale{start_ms:1000, clock_skew_max_ms:3_600_000}: every send_ns ≥ 0 (no underflow) and the run finishes;
    // sale{start_ms:0, clock_skew_max_ms:0} → buyer_schedule == buyer_schedule without sale (all fields)
}
#[test] fn trusted_clocks_sell_before_start() {
    // preset 04 shape + flipkart-like scenario: first_order_ns() < Some(10e9); with /boxes/2/reject_before_start true:
    // first_order_ns() ≥ Some(10e9) and requests_total{box="checkout",outcome="not_started"} > 0
}
#[test] fn refresh_storm_is_bounded() {
    // tiny conditional, app constant 3 s, buyer timeout 10 s, refresh{after_ms:500,max:3}, 200 buyers, idempotency off:
    // refreshes_total{box="buyers"} == 600 (every buyer refreshes 3×), duplicate_orders fails; idempotency on → passes;
    // the run is not truncated and unresolved_attempts == 0
}
#[test] fn patience_ends_retries() {
    // design whose checkout always errors (db_timeout_ms 1, pool_size 1, app 50 ms), buyers retry fixed 200 ms ×5, patience_ms 100:
    // outcome_counts().abandoned == number of buyers that saw an Error; buyer retries == 0
}
#[test] fn retry_after_is_honoured_exactly() {
    // unit test on next_try via a 1-buyer run whose only hop answers Throttled{retry_after_ms: 750} (use Task 6 later;
    // here: call the pub(crate) helper `retry_delay_ns(&Outcome::Throttled{retry_after_ms:750}, planned)` == 750_000_000,
    // and `retry_delay_ns(&Outcome::Throttled{retry_after_ms:0}, planned) == planned`)
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test buyers`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - `buyer_schedule` applies D5 and passes `prev` along the backoff sequence.
  - `init` sorts `arrivals` by `(send_ns, buyer)`.
  - `Refresh` and `Abandon` are gated by `tgen`.
  - Keep every P2a draw in its exact order. The skew comes from `trait_rng`, never from `buyer/{i}`.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS (the goldens unchanged).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Bots, identities and owners, and the edge pipeline

**Files:**
- Create: `sims/flashsale/model/src/edge/mod.rs`, `sims/flashsale/model/tests/bots.rs`
- Modify:
  - `sims/flashsale/model/src/{traffic.rs,model.rs,entities.rs,metrics.rs,checks.rs,truth.rs,real.rs,lib.rs}`
  - `sims/flashsale/model/tests/common/mod.rs` (`with_bots`)

**Interfaces:**
- Consumes: D1–D3, D7, D14; Task 3's `chains`, `bots`; Task 4's `Outcome`, `next_try`, `tgen`.
- Produces:

```rust
pub struct PlannedBot { pub bot: u32, pub arrive_ns: u64 }
pub fn bot_schedule(scenario: &Scenario, seed: Seed) -> Vec<PlannedBot>        // empty without scenario.bots
pub(crate) enum EdgeStep { Pass { after_ns: u64 }, Held, Reject(Outcome) }
pub(crate) struct EdgeState { /* Option<…> per edge kind, filled by Tasks 6–10; until then every hop answers Pass{0} */ }
// model.rs
fn edge_next(&mut self, ctx, a: u32); fn release(&mut self, ctx, a: u32); fn edge_reject(&mut self, ctx, a: u32, o: Outcome)
fn bot_next(&mut self, ctx, account: u32, o: Outcome)                            // D7; Event::BotNext{bot}, Event::EdgeNext{attempt}
// checks.rs
CheckFacts += #[serde(default, skip_serializing_if = "Vec::is_empty")] pub owners: Vec<u32>
```

  - `Buyer` gains `owner: u32` and `bot: u32` (`NONE` for humans). The bot entity is `Bot { next_account, account_tries, done, stream }`.
  - `route` starts at the attempt's chain `core`.
  - Metrics: the bots box records `requests_total{box,outcome}`; per SKU, `bot_orders_confirmed_total{sku}`.
  - `tests/common/mod.rs` gains `pub fn with_bots(design: Value, scenario: Value, to: &str, bots: Value) -> (Value, Value)`. It appends `{"id":"bots","kind":"bots"}` and a `bots → to` http link, and sets `scenario.bots`.

- [ ] **Step 1: Write the failing tests** in `tests/bots.rs` (seed `000000000000002a`, preset 04 shape, `alibaba-2012-mini`, `BOTS = {count:20, accounts_per_bot:25, arrival:{spike, window_ms:100}, attempts_per_account:3, gap: constant 50 ms, solve_prob:0.3, adapt:true}`, bots → `lb`):

```rust
#[test] fn bots_take_stock_through_many_accounts() {
    // bot_orders_confirmed_total{sku="sku-0"} > 0; per_user_limit == fail (an owner holds > 1) while duplicate_orders == pass;
    // fairness value < the same run without bots
}
#[test] fn bots_never_shift_humans() { /* buyer_plans() with and without bots are equal; bot_schedule(…) equal for two designs */ }
#[test] fn neutral_edges_keep_outcomes() {
    // edge_design(&[rate_limiter{token_bucket, rate 1_000_000, burst 1_000_000, global, backend_rtt constant 0}])
    // → outcome_counts() equal to the edge-less run (same seed). Stays green through Tasks 6–10.
}
#[test] fn owner_groups_per_user_limit() {
    // unit test of checks::evaluate: two confirmed orders for buyers 7 and 8 with owners[7] == owners[8] == 7 and limit 1 → per_user_limit fail;
    // owners empty → pass
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test bots`. Expected: FAIL.
- [ ] **Step 3: Implement** per D2, D3 and D7. Bot accounts are pushed after the humans in `init` with an empty `retry_backoff_ns`. `real.rs` sets `owners: Vec::new()`.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS (the goldens unchanged).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Rate limiter

**Files:**
- Create: `sims/flashsale/model/src/edge/limiter.rs` (state machine + unit tests), `sims/flashsale/model/tests/edge_limiter.rs`
- Modify: `sims/flashsale/model/src/{edge/mod.rs,model.rs,metrics.rs}`

**Interfaces:**
- Consumes: D9; `EdgeStep`; Task 4 `Throttled`.
- Produces:

```rust
pub(crate) enum Decision { Allow, Delay(u64), Reject }
pub(crate) struct Limiter { /* algorithm state per key slot */ }
impl Limiter {
    pub fn new(cfg: &RateLimiterConfig, identities: usize) -> Limiter;          // per_client: one slot per identity
    pub fn decide(&mut self, now_ns: u64, identity: u32) -> Decision;
}
```

  - The hop handler: `Allow` → `Pass{rtt}`, `Delay(d)` → `Pass{d + rtt}`, `Reject` → `Reject(Throttled{retry_after_ms.unwrap_or(0)})`. Here `rtt` is a `backend_rtt` sample from `box/{id}/limiter` when a backend link exists, else 0. The backend-down branch is wired in Task 11.
  - Metrics per D15.

- [ ] **Step 1: Write the failing tests.**
  - Unit tests in `edge/limiter.rs` (I = interval):

    ```rust
    #[test] fn token_bucket_allows_burst_then_rate() { /* rate 10, burst 5: six decides at t=0 → 5 Allow, 1 Reject; at t=100 ms → Allow */ }
    #[test] fn leaky_bucket_delays_up_to_burst() { /* rate 10, burst 2, four at t=0 → Allow, Delay(100 ms), Delay(200 ms), Reject */ }
    #[test] fn fixed_window_double_burst_at_boundary() { /* rate 10, window 1000: 10 Allow at 999 ms, 10 Allow at 1000 ms, 11th Reject → 20 in 1 ms */ }
    #[test] fn sliding_window_caps_the_boundary_burst() { /* same pattern: 10 at 999 ms Allow, 0 Allow at 1000 ms, 5 Allow at 1500 ms */ }
    #[test] fn per_instance_limits_multiply() { /* instances 3, rate 10, burst 5 token bucket, 100 decides at t=0 → 15 Allow */ }
    #[test] fn per_client_keys_are_independent() { /* rate 1, burst 1: identities 0 and 1 each Allow once at t=0, then Reject */ }
    #[test] fn huge_elapsed_does_not_overflow() { /* token bucket, rate 1_000_000, decide at 0 and at u64::MAX/2 → Allow, no panic */ }
    ```

  - Integration tests in `tests/edge_limiter.rs`:

    ```rust
    #[test] fn retry_after_wave_is_synchronized_and_bounded() {
        // edge_design(&[limiter{token_bucket, rate 50, burst 50, global, retry_after_ms 1000}]), 2000 buyers spike 200 ms:
        // throttled > 0; peak 100-ms-bucket count of the limiter's requests_total after t = 1000 ms is ≥ 2× the same run
        // with retry_after_ms absent (full-jitter backoff); not truncated; unresolved_attempts == 0
    }
    #[test] fn per_client_limit_does_not_stop_multi_account_bots() {
        // limiter per_client rate 1 burst 1 in front of lb, with_bots(…, "limiter", BOTS): bot_orders_confirmed_total > 0
    }
    ```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale limiter`. Expected: FAIL.
- [ ] **Step 3: Implement** per D9.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS (`neutral_edges_keep_outcomes` included).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Bot filter

**Files:**
- Create: `sims/flashsale/model/src/edge/filter.rs`, `sims/flashsale/model/tests/edge_filter.rs`
- Modify: `sims/flashsale/model/src/{edge/mod.rs,model.rs,metrics.rs}`

**Interfaces:**
- Consumes: D8, D16 (`TAG_SCREEN`); Task 5 identities.
- Produces:

```rust
pub(crate) struct Traits { pub screen_u: f64, pub act_u: f64, pub solve_ns: u64 }
pub(crate) fn traits(seed: Seed, identity: u32, solve_time: Option<&Dist>) -> Traits   // draw order: screen_u, act_u, solve sample
pub(crate) struct Filter { cleared: Vec<bool> /* per identity */ }
impl Filter { pub fn visit(&mut self, cfg: &BotFilterConfig, bots: Option<&BotsSpec>, identity: u32, is_bot: bool, t: &Traits, inspect_ns: u64) -> EdgeStep }
```

  - Metrics per D15. `blocked_total{who}` uses the truth (`is_bot`), not the filter's opinion.

- [ ] **Step 1: Write the failing tests** in `tests/edge_filter.rs`. The design is `edge_design(&[filter])` with `with_bots(…, "filter", BOTS)`, unless a test says otherwise:

```rust
#[test] fn filter_catches_bots_and_blocks_some_humans() {
    // deny, detect 0.9, fp 0.02: blocked_total{who="bot"} > 0; blocked_total{who="human"} in 20..=60 (2% of 2000 ± 3σ)
}
#[test] fn challenge_abandonment_drops_humans() { /* challenge abandon 0.5, fp 0.2: abandoned_total{box="filter"} in 140..=260 */ }
#[test] fn adaptive_bots_rotate_accounts() { /* deny, detect 0.5: bot orders with adapt true ≥ with adapt false */ }
#[test] fn tarpit_slows_flagged() { /* tarpit delay 500, fp 1.0, no bots: buyers latency p50 ≥ 500 ms */ }
#[test] fn cleared_identity_is_not_rechallenged() { /* unit: Filter::visit twice for a human who passed → second answer Pass{inspect} */ }
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale filter`. Expected: FAIL.
- [ ] **Step 3: Implement** per D8.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Waiting room (all four modes)

**Files:**
- Create: `sims/flashsale/model/src/edge/room.rs`, `sims/flashsale/model/tests/edge_room.rs`
- Modify: `sims/flashsale/model/src/{edge/mod.rs,model.rs,metrics.rs}`

**Interfaces:**
- Consumes: D10, D3 (`Held`, `release`), D4 (patience); `scenario.sale`.
- Produces:
  - **Pure parts, in `room.rs`, unit-tested without a `Ctx`:**

    ```rust
    pub(crate) fn allowed(outflow_per_s: u32, open_ns: u64, now_ns: u64) -> u64     // u128 math
    pub(crate) struct DcView { synced: u64, local: Vec<u64> }
    impl DcView { pub fn admits(&self, dc: usize, max_active: u64) -> bool; pub fn admitted(&mut self, dc: usize); pub fn sync(&mut self, active: u64) }
    pub(crate) fn shuffle(xs: &mut [u32], rng: &mut impl Rng)                       // j = r % (i+1), i from len-1 down to 1
    ```

  - **`Room`** holds `queue: VecDeque<u32>`, per-identity `admitted_ns: Vec<u64>` (`u64::MAX` = none), `seq: Vec<u32>`, a session `gen`, `active` and `admitted_total`.
  - **Events:** `RoomOpen{edge}`, `RoomTick{edge}`, `RoomPoll{attempt,tgen}`, `RoomSync{edge}`, `SessionExpire{identity,gen}`.
  - **Verification:** `verify_at_checkout` is checked in `thread_granted` (D3).
  - **Final outcome:** an identity's final outcome ends its session once.

- [ ] **Step 1: Write the failing tests.**
  - Unit tests in `room.rs`:

    ```rust
    #[test] fn outflow_budget_is_integer_exact() { assert_eq!(allowed(3, 0, 999_999_999), 2); assert_eq!(allowed(3, 0, 1_000_000_000), 3); assert_eq!(allowed(3, 5, 4), 0); }
    #[test] fn stale_global_state_overshoots() { /* 4 DCs, max 100: each DC admits while synced+local<100 → 400 admitted before a sync; 1 DC → 100 */ }
    #[test] fn shuffle_is_a_seeded_permutation() { /* same seed → same order; sorted result == 0..n */ }
    ```

  - Integration tests in `tests/edge_room.rs`. The design is `edge_design(&[room])` on the preset 04 shape, with 2000 buyers, stock 500, `uniform` 4000 ms arrival, `outflow_per_s` 100 and `poll_ms` 1000, unless a test says otherwise:

    ```rust
    #[test] fn fifo_and_fair_timestamp_are_fair_random_is_not() {
        // fairness value: fifo ≥ 0.9, fair_timestamp ≥ 0.9, random < 0.9 and < fair_timestamp's; oversold pass in all three
    }
    #[test] fn shuffled_prequeue_randomises_only_early_arrivals() {
        // sale start 2000: fairness(shuffled) < fairness(fifo); admitted order of post-start arrivals is FIFO (accessor room_admissions())
    }
    #[test] fn room_shields_checkout() { /* max queue_depth{box="checkout"} with room < without room */ }
    #[test] fn session_expiry_requeues() { /* session_ms 500, app constant 1 s, retries: sessions_expired_total > 0 */ }
    #[test] fn held_attempts_end_with_the_run() {
        // outflow 1/s, duration 20 s: Finished{truncated:false}; checks: oversold pass, payment_order_match pass, undersold pass
    }
    #[test] fn verify_blocks_bypassing_bots() {
        // with_bots(…, "lb", BOTS): verify true → bot orders 0 and requests_total{box="checkout",outcome="blocked"} > 0; verify false → bot orders > 0
    }
    #[test] fn patience_abandons_in_room() { /* patience_ms 2000, outflow 10: abandoned_total{box="buyers"} > 0 */ }
    #[test] fn overshoot_with_many_datacenters() { /* max_active 50, datacenters 8, sync 2000: max overshoot{box="room"} > 0; datacenters 1 → 0 */ }
    ```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale room`. Expected: FAIL.
- [ ] **Step 3: Implement** per D10.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Lottery and invite tokens

**Files:**
- Create: `sims/flashsale/model/src/edge/lottery.rs`, `sims/flashsale/model/tests/edge_lottery.rs`
- Modify: `sims/flashsale/model/src/{edge/mod.rs,model.rs,metrics.rs}`

**Interfaces:**
- Consumes: D11, D4 (`Entered`, `NotSelected`), D7 (bots on `Entered`), `TAG_NOTIFY`.
- Produces:

```rust
pub(crate) fn draw(entries: &mut [u32], winners: usize, rng: &mut impl Rng) -> usize   // partial Fisher–Yates; returns k = min(winners, len); entries[..k] win
pub(crate) struct Lottery { entries: Vec<u32>, entered: Vec<bool>, token_ns: Vec<u64> /* u64::MAX none */, drawn: bool }
// Events: LotteryDraw{edge}, TokenNotify{identity}; TokenNotify restarts a human chain with tries = 1, or resumes a bot account
```

- [ ] **Step 1: Write the failing tests.**
  - Unit test: `#[test] fn draw_picks_k_distinct_seeded()`. With 10 entries and 3 winners, `k == 3`, the winners are distinct, and the same seed gives the same winners.
  - Integration tests in `tests/edge_lottery.rs`. The design is `edge_design(&[lottery{window 5000, tokens 600, dedupe, ttl 60000, notify uniform 0–2 s, verify true}])` on the preset 04 shape, with 2000 buyers on a `uniform` 4000 ms arrival:

    ```rust
    #[test] fn lottery_issues_tokens_and_decouples() {
        // entries_total == 2000; tokens_issued_total{who="human"} == 600; losers_total == 1400; confirmed ≤ 500; oversold pass
    }
    #[test] fn no_dedupe_inflates_entries() { /* double_click_prob 0.5, dedupe false: entries_total > 2000; tokens issued < 600 */ }
    #[test] fn token_ttl_expires_slow_winners() { /* ttl 1000, notify uniform 0–3 s: requests_total{box="lottery",outcome="token_expired"} > 0 */ }
    #[test] fn late_entries_are_not_selected() {
        // arrival uniform 8000 (half after the draw): requests_total{outcome="not_selected"} > 0; not truncated; payment_order_match pass
    }
    #[test] fn filter_before_the_draw_keeps_bots_out() {
        // buyers+bots → filter(deny, detect 0.9) → lottery vs buyers+bots → lottery → filter:
        // tokens_issued_total{who="bot"} filter-first < lottery-first
    }
    ```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale lottery`. Expected: FAIL.
- [ ] **Step 3: Implement** per D11.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: CDN / edge cache

**Files:**
- Create: `sims/flashsale/model/src/edge/cdn.rs`, `sims/flashsale/model/tests/edge_cdn.rs`
- Modify: `sims/flashsale/model/src/{edge/mod.rs,model.rs,metrics.rs}`

**Interfaces:**
- Consumes: D12; `resources::Servers` for the origin.
- Produces:

```rust
pub(crate) enum Get { Hit, Stale { revalidate: bool }, Join, Fetch }
pub(crate) struct Page { expires_ns: u64, stale_until_ns: u64, has_copy: bool, leader: Option<u32> /* fetch id */ }
impl Page {
    pub fn on_get(&mut self, cfg: &CdnConfig, now_ns: u64) -> Get;     // pure: decides only
    pub fn on_fetched(&mut self, cfg: &CdnConfig, now_ns: u64);       // sets expires/stale_until when cacheable
}
// Event: OriginDone{edge, fetch}; fetches live in a slab with their waiter list (VecDeque<u32>)
```

- [ ] **Step 1: Write the failing tests.**
  - Unit tests in `cdn.rs`:
    - `fresh_hit_then_expiry_miss`;
    - `collapsing_joins_inflight_fetch` (miss → `Fetch`, then a second miss → `Join`);
    - `async_swr_serves_stale_and_revalidates_once` (two gets in grace → `Stale{revalidate:true}`, then `Stale{revalidate:false}`);
    - `naive_swr_first_fetches_others_stale`;
    - `uncacheable_with_collapsing_serializes` (the second get → `Join`, and after `on_fetched` the page is still not cacheable).
  - Integration tests in `tests/edge_cdn.rs`. The design is `edge_design(&[cdn{edge constant 2 ms, ttl 500, stale 0, swr none, origin constant 50 ms, origin_concurrency 4}])`, with 2000 buyers on a 2000 ms spike:

    ```rust
    #[test] fn stampede_without_collapsing() {
        // origin_fetches_total(collapsing false) ≥ 10 × origin_fetches_total(collapsing true); collapsing true → fetches ≤ 2·(run_ms/ttl)+2
    }
    #[test] fn convoy_when_uncacheable() { /* cacheable false, collapsing true: buyers p99 > 3× the hit_for_miss true run */ }
    #[test] fn async_swr_hides_origin_latency() { /* swr async, stale 10000: buyers p99 < the swr none run's p99 */ }
    #[test] fn bots_and_retries_skip_the_page() { /* with_bots(…,"cdn",BOTS): origin_fetches_total unchanged vs no bots */ }
    ```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale cdn`. Expected: FAIL.
- [ ] **Step 3: Implement** per D12.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Fault timeline

**Files:**
- Create: `sims/flashsale/model/src/faults.rs`, `sims/flashsale/model/tests/faults.rs`
- Modify: `sims/flashsale/model/src/{model.rs,postgres.rs,edge/limiter.rs,edge/mod.rs,metrics.rs,validate.rs (B7–B9 rows),lib.rs}`

**Interfaces:**
- Consumes: D13; Task 3's `topo.faults` and `FAULT_TABLE`; B7–B10.
- Produces:

```rust
pub(crate) struct Faults { /* per target box ix: latency_ns, jitter_ns + fault index, down: bool, pause: Option<(u64,u64)>, last_kill_ns */ }
impl Faults {
    pub fn extra_ns(&mut self, box_ix: usize, now_ns: u64) -> u64;       // latency ± jitter (stream fault/{i}) + remaining pause
    pub fn is_down(&self, box_ix: usize) -> bool;
    pub fn paused_until(&self, box_ix: usize, now_ns: u64) -> Option<u64>;
    pub fn killed_since(&self, box_ix: usize, t_ns: u64) -> bool;          // a kill/down started after t_ns
}
// Events FaultStart{fault}, FaultEnd{fault}; model.rs: fn fault_start(&mut self, ctx, i), fn fault_end(&mut self, ctx, i)
// postgres.rs: fn kill_store(&mut self, ctx, s: usize, reason: AbortReason)   // wait-timeout removal path for every live txn of s
// Effect::Unavailable { attempt }   // connect while the store is down, deferred like TooManyClients
```

  - **Hooks:**

    | Call site | Fault effect |
    |---|---|
    | `start_service` | `+ extra_ns(store box)` |
    | `stmt_done` inside a pause | Re-scheduled by the pause length |
    | `connect` | `is_down` → `Effect::Unavailable` |
    | `start_payment` | Draws first, then adds `extra_ns` or fails at once |
    | `payment_done` | `killed_since(pay box, Attempt.pay_started_ns)` → the deadline path |
    | Limiter backend | Down → `on_backend_down`; latency or pause added to the rtt |

  - **Counts:** `OutcomeCounts` gains `unavailable` and `connection_lost`. Errors count as `errors_total{code="unavailable"}`.
  - **Gauge:** `fault_active{kind,role}`.
  - **Test accessor:** `pub fn db_locks_held(&self) -> u32`.
  - **Step 0 (reconcile):** add the B7 store rows, the B8 `failover` row and the B9 `queue_consumer` rows only if their hooks exist. List what was added or skipped in the report.

- [ ] **Step 1: Write the failing tests** in `tests/faults.rs` (preset 04 shape, `alibaba-2012-mini`, seed `000000000000002a`, 100 ms buckets):

```rust
#[test] fn store_pause_stalls_then_recovers() {
    // pause stock_store at 1000 for 6000: Σ orders_confirmed_total over buckets starting in [1100, 6900] == 0;
    // errors_total{box="checkout",code="timeout"} > 0; confirmed orders resume after 7000; oversold pass
}
#[test] fn kill_releases_locks_and_store_recovers() {
    // preset 02 shape, kill stock_store at 1000 for 500: outcome_counts().connection_lost > 0 and .unavailable > 0;
    // orders confirmed in buckets after 1600 > 0; db_locks_held() == 0 at the end; not truncated; oversold pass
}
#[test] fn restart_aborts_in_flight_only() { /* restart at 1000, no duration: connection_lost > 0, unavailable == 0 */ }
#[test] fn payment_down_restores_stock() {
    // down payment_provider 500 for 1000: requests_total{box="pay",outcome="failed"} > the no-fault run's;
    // oversold, undersold, payment_order_match all pass
}
#[test] fn payment_kill_loses_in_flight_replies() { /* kill payment_provider 1000 for 1000: requests_total{box="pay",outcome="timeout"} > 0 */ }
#[test] fn latency_fault_slows_statements() { /* latency stock_store 0 for 60000, latency 20, jitter 5: checkout p99 > the no-fault p99 + 20 ms */ }
#[test] fn fault_boundaries_are_clean() {
    // faults: pause [0, 500), pause [500, 1000) adjacent; kill at 59_000 with no duration (past run end); every check defined;
    // not truncated; db_locks_held() == 0
}
#[test] fn faults_never_shift_buyer_or_payment_draws() { /* buyer_plans() equal with and without faults */ }
#[test] fn backend_down_fail_open_vs_closed() {
    // edge_design(&[limiter{token_bucket, rate 100, burst 100, global, backend_rtt constant 1 ms}]) + cache_kv box (B1) + ratelimit_backend link,
    // fault down on ratelimit_backend at 500 for 1000: fail_open → no throttled in buckets [600, 1400] and backend_errors_total > 0;
    // fail_closed → no allowed in buckets [600, 1400]
}
```

- [ ] **Step 2: Run** `cargo test -p failcraft-sim-flashsale --test faults`. Expected: FAIL.
- [ ] **Step 3: Implement** per D13 and the hooks table.
- [ ] **Step 4: Run** `cargo test -p failcraft-sim-flashsale && cargo clippy -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code && cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Presets 9–10, scenarios, conformance vectors (data) and the Go preset test

**Files:**
- Create:
  - `testdata/flashsale/presets/09-waiting-room.json`, `testdata/flashsale/presets/10-lottery.json`
  - `testdata/flashsale/scenarios/{kylie-2016-mini,snkrs-draw-mini,flipkart-2014-mini,alibaba-2012-faults}.json`
  - `testdata/conformance/flashsale-edge.json`
- Modify: `cli/internal/flashsale/design_test.go`

**Interfaces:**
- Consumes: Task 1 field names; B2 (preset 06), preset 04; A8 conformance format.
- Produces:
  - **Preset 09** (base 06, B2). Boxes, in order: `buyers`, `cdn`, `room`, then 06's `lb`, `checkout`, `<store>` and `pay`, verbatim.
    - `cdn`: `{edge_time constant 2_000_000, ttl_ms 1000, stale_ms 5000, swr async, collapsing true, cacheable true, hit_for_miss false, origin_time log_normal median 40_000_000 sigma 0.5, origin_concurrency 8}`.
    - `room`: `{mode fair_timestamp, outflow_per_s 200, max_active 400, session_ms 120000, poll_ms 1000, datacenters 1, sync_ms 1000, verify_at_checkout true}`.
    - Links: `buyers→cdn`, `cdn→room`, `room→lb` (all `http`), then 06's links.
  - **Preset 10** (base 04). Boxes, in order: `buyers`, `bots`, `filter`, `limiter`, `lottery`, then 04's `lb`, `checkout`, `pg` and `pay`, verbatim.
    - `filter`: `{inspect_time constant 1_000_000, detect_prob 0.9, false_positive_prob 0.02, action {kind challenge, abandon_prob 0.3, solve_time uniform 3e9–10e9}}`.
    - `limiter`: `{algorithm token_bucket, rate_per_s 2, burst 5, window_ms 1000, scope {kind per_client}, on_backend_down fail_open, backend_rtt constant 0, retry_after_ms 1000}`.
    - `lottery`: `{entry_window_ms 10000, tokens 600, dedupe true, token_ttl_ms 300000, notify uniform 0–5e9, verify_at_checkout true}`.
    - Links, in order: `buyers→filter`, `bots→filter`, `filter→limiter`, `limiter→lottery`, `lottery→lb`, then 04's links.
  - **Scenarios.** Each copies `alibaba-2012-mini` except where stated:

    | File | Changes |
    |---|---|
    | `kylie-2016-mini` | arrival `uniform` 4000; `sale {start_ms 2000, clock_skew_max_ms 0}` |
    | `snkrs-draw-mini` | arrival `uniform` 8000; `bots {count 20, accounts_per_bot 25, arrival spike 1000, attempts_per_account 3, gap constant 50_000_000, solve_prob 0.3, adapt true}` |
    | `flipkart-2014-mini` | stock 100; arrival `uniform` 10000; `sale {start_ms 10000, clock_skew_max_ms 3000}` |
    | `alibaba-2012-faults` | `faults [{at_ms 1000, role stock_store, kind pause, duration_ms 6000}, {at_ms 9000, role payment_provider, kind down, duration_ms 1000}]` |

  - **`flashsale-edge.json`:** `{"version":1, "seed":"000000000000002a", "duration_ms":60000, "scenario":"flashsale/scenarios/kylie-2016-mini.json", "cases":[…]}`.

    | name | preset | scenario | patch | expect |
    |---|---|---|---|---|
    | `p9-fair-timestamp` | 09 | default | `{}` | checks `oversold` pass, `fairness` pass |
    | `p9-random-polling` | 09 | default | `{"/boxes/2/mode":"random"}` | `oversold` pass, `fairness` warn |
    | `p9-shuffled-prequeue` | 09 | default | `{"/boxes/2/mode":"shuffled_prequeue"}` | `oversold` pass; `counters_gt0` `admitted_total{box="room"}` |
    | `p10-lottery` | 10 | `snkrs-draw-mini` | `{}` | `oversold`, `duplicate_orders`, `payment_order_match` pass; `counters_gt0` `tokens_issued_total{box="lottery",who="human"}`, `blocked_total{box="filter",who="bot"}` |
    | `p10-bots-bypass-verified` | 10 | `snkrs-draw-mini` | `{"/links/1/to":"lb"}` | `per_user_limit` pass; `counters_gt0` `requests_total{box="checkout",outcome="blocked"}` |
    | `p10-bots-bypass-unverified` | 10 | `snkrs-draw-mini` | `{"/links/1/to":"lb","/boxes/4/verify_at_checkout":false}` | `per_user_limit` fail; `counters_gt0` `bot_orders_confirmed_total{sku="sku-0"}` |
    | `p4-clock-skew-trusted` | 04 | `flipkart-2014-mini` | `{}` | `fairness` warn |
    | `p4-clock-skew-server-start` | 04 | `flipkart-2014-mini` | `{"/boxes/2/reject_before_start":true}` | `fairness` pass; `counters_gt0` `requests_total{box="checkout",outcome="not_started"}` |
    | `p4-faults` | 04 | `alibaba-2012-faults` | `{}` | `oversold`, `undersold`, `payment_order_match` pass; `counters_gt0` `errors_total{box="checkout",code="timeout"}`, `requests_total{box="pay",outcome="failed"}` |

  - **Go:**
    - `TestListPresetsAndIDsOfKind` asserts `len(ps) == 10`, `ps[8].ID == "09-waiting-room"` and `ps[9].ID == "10-lottery"`;
    - new `TestEdgePresetsAreSimulationOnly`: `Unsupported()` of preset 9 contains `"box cdn: kind cdn has no real-mode implementation yet (simulation only)"` and `"box room: kind waiting_room has no real-mode implementation yet (simulation only)"`. Preset 10's contains `"box bots: kind bots has no real-mode implementation yet (simulation only)"`.

- [ ] **Step 1: Write the failing Go test**, then run `cd cli && go test ./internal/flashsale/ -run 'Presets'`. Expected: FAIL (presets 9 and 10 are missing).
- [ ] **Step 2: Write** the eight JSON files.
- [ ] **Step 3: Run** `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/flashsale testdata/conformance/flashsale-edge.json && cd cli && go test ./internal/flashsale/`. Expected: PASS. The engine-side verification of these files is Task 13.
- [ ] **Step 4:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Conformance, qualitative preset tests, goldens, wasm and browser replay

**Files:**
- Create: `sims/flashsale/model/tests/edge_presets.rs`, `testdata/goldens/flashsale-traffic-edge.json`
- Modify: `sims/flashsale/model/tests/conformance.rs`, `sims/flashsale/ui/test/validation-vectors.json`

**Interfaces:**
- Consumes: Tasks 2–12.
- Produces:
  - **Conformance.** `conformance_vectors_hold` iterates every `testdata/conformance/flashsale*.json`, sorted by name, with the same per-case logic.
  - **Goldens.** `flashsale-traffic-edge.json` holds four cases, each `{name, request}`, with `duration_ms` 60000, `bucket_ms` 100, `max_events` 50000000 and seed `000000000000002a`. `make goldens` fills the hashes:
    - `preset-09-waiting-room-kylie-seed42`;
    - `preset-10-lottery-snkrs-seed42`;
    - `preset-04-flipkart-skew-seed42`;
    - `preset-04-faults-seed42`.
  - **Validation vectors** (appended): `edge-chain-ok` (preset 10's design, `ok: true`), `lb-to-room` (`ok: false`), `two-rooms` (`ok: false`).

- [ ] **Step 1: Write the failing tests.**
  - `tests/edge_presets.rs`:

    ```rust
    #[test] fn preset09_room_beats_no_room() { /* kylie: preset 09 vs a copy with the "room" box and its link removed and /links/1/to = "lb" (cdn → lb): max queue_depth{box="checkout"} lower with the room; fairness ≥ 0.9 with it */ }
    #[test] fn preset10_filter_cuts_bot_units() { /* snkrs: bot_orders_confirmed_total with filter < with filter bypassed (bots and buyers → limiter) */ }
    #[test] #[ignore] fn write_edge_golden_skeleton() { /* writes the four {name, request} cases, keys sorted, to testdata/goldens/flashsale-traffic-edge.json */ }
    ```

  - Run `cargo test -p failcraft-sim-flashsale --test conformance --test edge_presets`. Expected: FAIL until the expectations hold.
- [ ] **Step 2: Make the expectations hold.** If a conformance status differs, tune only these knobs:
  - preset 09: `outflow_per_s` (100–400), `poll_ms` (500–5000);
  - `kylie-2016-mini`: `count` (1000–4000);
  - `snkrs-draw-mini`: `bots.count` (10–50);
  - `flipkart-2014-mini`: `clock_skew_max_ms` (1000–5000).

  Never edit an expectation. Record every tuned value in the report. If no setting in these ranges works, report BLOCKED with the observed values.
- [ ] **Step 3: Goldens.**
  - Snapshot the existing goldens: `shasum -a 256 testdata/goldens/*.json > target/p2c-goldens-before.sha`.
  - Run `cargo test -p failcraft-sim-flashsale --test edge_presets -- --ignored write_edge_golden_skeleton`, then `PATH=/opt/homebrew/bin:$PATH make goldens`.
  - Run `shasum -a 256 -c target/p2c-goldens-before.sha`. Expected: every pre-existing file `OK`. Any `FAILED` line is a determinism regression: stop and fix, never accept.
  - Run `cp testdata/goldens/flashsale-traffic-edge.json "${TMPDIR:-/tmp}/edge.first.json" && PATH=/opt/homebrew/bin:$PATH make goldens && cmp testdata/goldens/flashsale-traffic-edge.json "${TMPDIR:-/tmp}/edge.first.json"`. Expected: no output.
- [ ] **Step 4: Run** `cargo clippy --workspace --all-targets -- -D warnings` (strict, with no `-A dead_code`), then `PATH=/opt/homebrew/bin:$PATH make test`, then `PATH=/opt/homebrew/bin:$PATH make e2e`. Expected: all pass, and `determinism.spec.ts` replays the new golden file in Chromium, Firefox and WebKit with identical hashes.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Performance smoke and full CI

**Files:**
- Modify: `sims/flashsale/model/tests/perf.rs`, `CONTRIBUTING.md` (one line in the repo map: `sims/flashsale/model/src/edge/` and `faults.rs`)

**Interfaces:**
- Consumes: presets 9 and 10 and their scenarios.
- Produces: `#[test] #[ignore] fn preset09_and_10_finish_under_a_second()`. In release mode, each of the two default runs (60 s) finishes in under 1 s of wall time. Print both elapsed times.

- [ ] **Step 1: Add** the test, then run `PATH=/opt/homebrew/bin:$PATH make perf`. Expected: PASS, with the elapsed times printed. Record them in the report as the P2c baseline beside P2a's (13,757 events in 7.57 ms).
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0 (fmt, clippy, schema-check, tests, typecheck, lint, e2e in 3 browsers).
- [ ] **Step 3:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

There is one shared working tree. Parallel-safe means the tasks have disjoint files and no interface dependency, **and** neither task's commands compile, or read under `--locked`, anything the other is editing. `Cargo.lock` never changes in P2c.

- **Before P2c:** P2b complete and reconciled (B1–B14). No P2d lane-A task in flight on the shared files.
- **Wave 1:** Task 1 alone. Every other task compiles `failcraft-schema` or reads its field names.
- **Wave 2:** three lanes in parallel.
  - **Lane A (sim crate):** Tasks 3 → 4 → 5 → 6 → 7 → 8 → 9 → 10 → 11, strictly sequential. They share `model.rs`, `validate.rs`, `metrics.rs`, `edge/mod.rs` and `tests/common/mod.rs`, and one crate fails to compile for all of them while any one is mid-edit.
  - **Lane B:** Task 2. It compiles only `failcraft-schema` (the export bin) and TypeScript, and never builds the sim crate or wasm.
  - **Lane D:** Task 12. It writes JSON and one Go test, and runs only `go test ./internal/flashsale/` and biome on its own paths. The Rust tests read presets by name, never by globbing the directory, so the new files cannot disturb lane A.
- **Wave 3:** Task 13. It needs Tasks 2, 11 and 12.
- **Wave 4:** Task 14.
- **Not parallel, although their files are disjoint:**
  - Task 2 ∥ Task 1: Task 2 regenerates schemas from Task 1's types.
  - Anything ∥ Task 13 or Task 14: both run the workspace-wide `make test` / `make e2e` / `make ci`.
  - Any P2c lane-A task ∥ any P2b or P2d task touching `sims/flashsale/model` or `schema/src/flashsale`.

**Blocks execution:** P2b must have landed. Without it, B1 (`cache_kv`), B2 (preset 06) and B7 (store hooks) are guesses.

## Self-review notes

1. **Spec coverage:**

   | Requirement | Task(s) |
   |---|---|
   | §7.3 Buyers: refresh storms, decorrelated jitter, abandonment, clock skew | 4 |
   | Bots: per-user limits via accounts, direct API link, adapt, share | 5, 7 |
   | CDN: all five behaviours | 10 |
   | Bot filter: threshold as an operating point, false positives, challenge abandonment, tarpit | 7 |
   | Rate limiter: leaky vs token, fixed vs sliding, per-instance multiply, fail-open/closed, `Retry-After` waves | 6, 11 |
   | Waiting room: four modes, outflow, session expiry, stale-state overshoot | 8 |
   | Lottery: window, draw, tokens, filter before the draw | 9 |
   | §7.4 bot share and retry policy | 4, 5 |
   | §7.4 fault timeline; §7.7 faults target roles | 1, 3, 11 |
   | §7.2 presets 9–10 | 12, 13 |
   | §7.5 checks unchanged, with bot owners | 5 |
   | §8.4 determinism | Global Constraints, D16, golden gates in 3–11 and 13 |

   - "Live outflow rate" is modelled as a configured constant: the admitted rate is observable through `admitted_total`. Adaptive outflow (Queue-it safety net) is not modelled, and nothing in the spec pins it.
   - Gaps that are deliberate and owned elsewhere: DNS (P9 proposal), leases/XFetch (P2b), the UI (P3b), real mode (P6b/P6c).
2. **Step scan.** Every test names its inputs and assertions. The two places where values depend on the run (Task 13's conformance statuses, Task 7's binomial ranges) state fixed tuning knobs and ranges, plus a BLOCKED path, as P2a Task 12 did.
3. **Type consistency.** These names and signatures match across tasks: `EdgeStep`, `Outcome::Throttled{retry_after_ms}`, `trait_rng(seed, identity, tag)`, `TAG_*`, `Chain{hops, core}`, `FaultTopo{fault, targets}`, `FAULT_TABLE`, `backoff_ns(b, retry_no, prev_ns, rng)`, `CheckFacts.owners`, the D15 metric IDs, and the conformance pointers (`/boxes/2` = room in 09 and checkout in 04; `/boxes/4` = lottery and `/links/1` = the bots link in 10).
4. **Review Focus.** All five items have a pinned test in their owning task. The sixth, the golden invariance, is a gate in every lane-A task.
5. **Proportion.** Code blocks are type signatures and test sketches. Bodies appear only as one-line formulas (D5, D6, D9, D16), which the tests alone would not pin.
