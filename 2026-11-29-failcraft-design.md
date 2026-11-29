# Failcraft: Design Document

|                        |                                                                                     |
| ---------------------- | ----------------------------------------------------------------------------------- |
| **Status**             | Approved by owner, 2026-11-29                                                       |
| **Date**               | 2026-11-29                                                                          |
| **License**            | Apache-2.0                                                                          |
| **Live site**          | `failcraft.vercel.app` (free when checked on 2026-11-29; `failcraft.dev` also free) |
| **CLI**                | `failcraft`                                                                         |
| **First simulation**   | FlashSale Lab (e-commerce flash sale)                                               |
| **Research**           | [`docs/research/`](docs/research/): sourced findings behind every technology choice |
| **Approved UI mockup** | [`docs/mockups/workspace-v2.html`](docs/mockups/workspace-v2.html)                  |

Throughout this document:

- Decisions the project owner made are stated plainly.
- Decisions proposed by the assistant and not explicitly reviewed are marked **(proposal)**. They are collected in §15 so the owner can check them.
- Anything left to the builder is listed in §16.

---

## 1. Summary

Failcraft is an open-source platform of **interactive system simulations** for experienced engineers. Each simulation recreates a real-world situation where systems break under pressure. The first one is a flash sale: 2,000 people try to buy 500 headphones in the same second.

Users build or edit a backend architecture from **smart boxes**: components that understand the domain, such as a stock store that knows it holds stock. They run the architecture, watch it behave, inject failures, and compare designs. Every run reports **correctness**, not just speed: oversold units, duplicate orders, mismatched payments, fairness.

There are two ways to use Failcraft:

1. **Live site (hosted on Vercel).** Simulations run entirely **in the visitor's browser** on a Rust→WebAssembly engine. Nothing needs installing, there is no backend, and there are no accounts.
2. **Real mode (open-source repo).** The `failcraft` CLI runs the same design with **real software** on the user's own machine: Docker, the user's own local database/cache instances, or a local Kubernetes cluster. It fires real traffic and checks real results. The CLI opens a local copy of the same UI.

What sets Failcraft apart (from research, §17):

- Comparable tools (PaperDraw, SysSimulator, Breakscale, Five Nines) model only latency and throughput, with made-up numbers. None of them **checks correctness**, and none **connects the model to real infrastructure**.
- Failcraft does both. It also **calibrates** the model from real runs.
- Each design ships with the **real incident story** it reproduces, with sources (Alibaba 2012, Shopify 2016, and others).

---

## 2. Intent and why

- **Owner's goals:** a portfolio project treated as a real product, for learning and for career growth. It should be impressive engineering, not a toy.
- **User's goal:** experienced engineers want to _see_ cause and effect in distributed systems: race conditions, lock contention, retry storms, autoscaling lag. They want to test "what if" ideas safely, then confirm on real infrastructure that the effect really happens.
- **Why simulations plus real mode:**
  - Simulations are instant, free to host, and deterministic, so comparisons are fair.
  - Real mode proves the effect is real, not a modelling artefact.
  - Calibration links the two, which makes the model trustworthy.

## 3. Audience

- **Primary:** mid-level, senior and staff engineers, SREs, architects, and people preparing for system-design interviews.
- **Not targeted:** beginners and junior developers. There are no hand-holding tutorials. The UI is a dense, fast professional tool, closer to Grafana or Vercel than to Duolingo. Explanations are always available but stay out of the way.

## 4. Goals, non-goals, anti-goals

### Goals

1. A multi-simulation platform. New simulations plug in through one internal contract (§8.3). FlashSale Lab is built **completely** first; there is no "simple v1".
2. Users can edit architectures on a diagram of smart boxes, starting from ready-made designs.
3. Results are exact and explainable. Each correctness violation links to the exact events that caused it, for example "req #4512 and #4513 both read stock = 1".
4. Two simulation engines:
   - an **exact** engine that tracks every request, for up to about 1M buyers per run;
   - a **flow** engine for giant scale, such as Alibaba Double 11 peaks.
   - The two cross-check each other.
5. Real mode with real Postgres, MySQL, Valkey, Kafka, RabbitMQ, Kubernetes and more, on the user's machine. It downloads only what the current design needs.
6. The same UI shows modelled and real runs, and runs can be compared side by side.
7. Calibration: real measurements tune the model, and the UI shows "predicted vs measured".
8. Real-world grounding: designs and scenarios reproduce documented incidents and cite their sources.
9. Extras: **experiments** (parameter sweeps), **run reports** (Markdown/PDF), and **embeds** (a live mini simulation in a blog post or README).

### Non-goals (for now)

- **Challenge mode,** where users test their own checkout API. The architecture should not block adding it later.
- An AI helper, presentation mode, and headless runs of the browser engine.
- Accounts, cloud storage, a public gallery, comments and likes.
- Third-party plugins loaded at runtime. Plugins come only through the main repo.
- Hosted real-infrastructure sandboxes. The live site never runs real infrastructure.
- Running against production or UAT systems.
- The other two simulation ideas (Dispatch Arena, Commerce Reality Lab). They come later, on the same platform.

### Anti-goals (failure even if it "works")

- **Presenting modelled numbers as real benchmarks.** Every number must show where it came from: _exact (modelled)_, _estimated (flow)_ or _measured (real)_.
- **Generic boxes that can't detect oversells.** Correctness checking is the core value.
- **A tool that can harm other people's systems,** for example by pointing at remote clusters or flooding public URLs.
- **Using company branding** (logos, trade dress), or implying affiliation with the companies in our stories. We tell factual, sourced stories only.
- **A cluttered, tiny-text UI.** The owner explicitly rejected v1 of the mockup for this.

## 5. Constraints

- **Hosting:** Vercel. The live site is **static files only**: no server functions in the core product, no long-running servers, no WebSockets.
- **Open source:** Apache-2.0. Default container images must have OSI-approved licences. Source-available images are opt-in profiles only. Never use Bitnami images (moved to the unsupported `bitnamilegacy`) or LocalStack (requires an auth token since 2026.03).
- **User machines for real mode:** dev laptops (macOS on Apple Silicon with 16–32 GB, Linux, Windows with WSL2). The only hard requirement is Docker.
- **No accounts, no telemetry from the CLI.**
- **Determinism:** the same design, scenario, seed and engine version must give **identical** results in every browser and in the CLI.

---

## 6. Product overview

### 6.1 Core concepts

| Concept                | Meaning                                                                                                                                                  |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Simulation**         | A world with its own domain and smart boxes, e.g. FlashSale Lab.                                                                                         |
| **Smart box**          | A component on the diagram (Postgres, Kafka, waiting room…). It has an exact model, a flow model, UI metadata and, if possible, a real-mode counterpart. |
| **Design**             | A diagram: boxes, connections and box settings. Starts from a preset and can be edited.                                                                  |
| **Scenario**           | The situation: stock, buyers, arrival pattern, buyer behaviour, fault timeline.                                                                          |
| **Run**                | One execution of design + scenario + seed, in one mode: exact, flow or real.                                                                             |
| **Seed**               | Fixes all randomness, so runs replay exactly.                                                                                                            |
| **Profile**            | Calibration numbers (service times, capacities) used by the models. They come from defaults or from `failcraft calibrate`.                               |
| **Correctness checks** | Invariants evaluated after (and during) every run (§7.5).                                                                                                |
| **Story**              | A documented real incident tied to a preset and scenario, with sources.                                                                                  |

### 6.2 Live-site user journey

1. Land on the site and browse the **scenario library** (stories and presets).
2. Open one, e.g. _Alibaba 2012: naive checkout_. The workspace loads with the design, and **Run** gives results in under a second.
3. Watch requests flow, use the **timeline** (pause, rewind, 0.25× slow motion), and click a red marker to see _why it oversold_.
4. Edit the design: swap the stock strategy, add a waiting room, scale pods, inject a fault.
5. **Compare** two to four runs side by side, run with the same seed so buyer behaviour is identical.
6. **Experiment:** sweep a parameter (pods, retry policy, pool size) and chart the results.
7. **Share** a link (state is encoded in the URL), **export a report**, or **embed** a mini player.
8. Switch to the **flow engine** for giant-scale scenarios; results are labelled "estimated".

### 6.3 Real-mode user journey

1. Install Docker and the CLI (`brew install failcraft`, an install script, or a build from the cloned repo).
2. Run `failcraft up flashsale --design naive-checkout`. The CLI shows:
   - which services the design needs;
   - how much will be downloaded the first time;
   - the RAM needed, compared with RAM free.

   It then asks to confirm.
3. The CLI starts only the needed containers, waits until they are healthy, and opens the **local UI** at `http://127.0.0.1:<port>/?token=…`.
4. Run the scenario. Real traffic hits real services, and the UI shows live metrics, events and correctness checks from real data.
5. Compare the real run with the modelled prediction to see accuracy.
6. Optionally run `failcraft calibrate`, then import the profile into the browser model.
7. Export the run file and open it on the live site to share it.
8. `failcraft down` stops everything; `--purge` also deletes data; `failcraft prune` removes the images.

Targets:

- **Docker** (default).
- **Own local instances** via connection strings, e.g. `--postgres postgres://localhost:5432/dev`.
- **Local Kubernetes** (`--target k8s`). The CLI auto-creates a kind cluster or uses an existing local cluster.

### 6.4 Information architecture (live site)

The approved mockup ([`docs/mockups/workspace-v2.html`](docs/mockups/workspace-v2.html)) defines the look and the workspace layout.

| Area                           | Content                                                                                                                                                                                                                                   |
| ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Top bar**                    | Brand / simulation / scenario breadcrumb; links: Scenarios, Docs, Changelog, GitHub, "Run locally".                                                                                                                                       |
| **Tabs** (inside a simulation) | Workspace · Experiments · Compare · Runs · Calibration · Report                                                                                                                                                                           |
| **Workspace**                  | Page title, story description and badges (engine, seed, profile, scale). Then: a card with the diagram canvas and inspector, the timeline, a row of six stat cards, and "Why it oversold" (causal events) next to the correctness checks. |
| **Scenario library**           | Story cards and design presets.                                                                                                                                                                                                           |
| **Story pages**                | `/stories/<slug>`: what happened, sources, the preset that reproduces it, what to try, "Open in workspace".                                                                                                                               |
| **Docs**                       | Concepts, a reference page for every smart box (behaviours, parameters, sources), the real-mode guide, and how to add a simulation.                                                                                                       |
| **Embed**                      | `/embed?...`: a minimal player (play/pause, key metrics).                                                                                                                                                                                 |

Desktop-first. Landing, stories and docs must read well on mobile. The workspace is view-only on small screens **(proposal)**.

---

## 7. FlashSale Lab (first simulation)

### 7.1 Domain

These entities exist in both the model and real mode:

- **Buyers**
- **SKUs and stock**, with an optional per-user purchase limit
- **Reservations**, with a TTL
- **Orders**
- **Payments**: authorise, capture, refund, and pending/unknown outcomes
- **Idempotency keys**

A purchase attempt goes through these steps:

1. Arrive (optionally through the edge, a waiting room or a lottery).
2. Checkout request.
3. Reserve or decrement stock.
4. Create the order (synchronously or through a queue).
5. Pay.
6. Confirm, or else release, expire or refund.

### 7.2 Design presets (worst to best)

Each preset is a starting design users can edit. The stories link to documented incidents; sources are in [`docs/research/2026-11-29-research-notes.md`](docs/research/2026-11-29-research-notes.md).

| #   | Preset                                                                 | Teaches                                                                                         | Story                                                              |
| --- | ---------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| 1   | Naive read-modify-write                                                | Lost updates → oversell                                                                         | Alibaba Double 11, 2012                                            |
| 2   | `SELECT … FOR UPDATE`                                                  | Correct, but throughput collapses as concurrency rises; connection pool exhaustion              | Shopify (real bottleneck was DB connections)                       |
| 3   | Optimistic version column + retries                                    | Retry storms; jitter policies                                                                   | —                                                                  |
| 4   | Conditional atomic `UPDATE … WHERE stock >= q`                         | Simplest correct baseline. READ COMMITTED vs REPEATABLE READ (40001) on Postgres; MySQL differs | —                                                                  |
| 5   | Hot-row group commit / single coalescing writer                        | Batching N decrements into one                                                                  | Alibaba AliSQL / PolarDB                                           |
| 6   | Row per unit + `SKIP LOCKED` + TTL reservations                        | No single hot lock, ACID, no dual write                                                         | Shopify inventory reservations, 2026                               |
| 7   | Bucketed / sharded stock                                               | Parallelism; uneven drain → false "sold out"                                                    | DynamoDB write sharding (common pattern)                           |
| 8   | Redis/Valkey Lua reservation + async order queue + outbox + reconciler | Very fast; dual-write drift; failover loses confirmed writes                                    | Alibaba Cloud reference design                                     |
| 9   | Edge admission / waiting room in front of #6 or #8                     | Fairness modes; Shopify's random-polling unfairness vs the fair timestamp queue                 | Shopify / Kylie Cosmetics 2016; Cloudflare; Queue-it; Ticketmaster |
| 10  | Lottery / draw + invite tokens + bot filter                            | Decouples demand from inventory                                                                 | Nike SNKRS, Ticketmaster Verified Fan                              |

### 7.3 Smart-box catalogue

All boxes exist in both engines. The "Real mode" column gives the **default** first, then alternatives; _model only_ means it cannot run on a laptop. Research behind every row is in `docs/research/2026-11-29-tech-*.md`. The owner approved this list.

**Traffic**

| Box    | Key behaviours modelled                                                                                                                                                | Real mode                   |
| ------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------- |
| Buyers | think time, double-clicks, refresh storms, retry policy (none, fixed, exponential + full/decorrelated jitter), abandonment, client clock skew (Flipkart × Xiaomi 2014) | Failcraft traffic generator |
| Bots   | ignore per-user limits, call the API directly, adapt to defences, share of traffic                                                                                     | Generator bot profiles      |

**Edge**

| Box                         | Key behaviours modelled                                                                                                                                                                | Real mode                                                                                        |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| CDN / edge cache            | hit ratio, request collapsing, stale-while-revalidate (naive vs async), TTL-expiry stampede, convoy effect                                                                             | **Varnish 9.1**; nginx `proxy_cache`. Cloudflare/Fastly/CloudFront behaviour modelled            |
| Bot filter / WAF            | bot-score thresholds, false positives, challenge-induced abandonment, tarpit                                                                                                           | **CrowdSec**; ModSecurity + OWASP CRS                                                            |
| Rate limiter                | leaky vs token bucket; fixed (2× burst at the boundary) vs sliding window; per-instance limits multiply with replicas; Redis fail-open vs fail-closed; 429 + `Retry-After` retry waves | **nginx `limit_req` + Envoy global rate limit (Redis)**; APISIX, HAProxy                         |
| Waiting room                | FIFO, random, fair timestamp (signed cookie), shuffled pre-queue; live outflow rate; session expiry; overshoot from stale global state                                                 | **Failcraft's own** (OpenResty or a small service + Valkey). No mature open-source option exists |
| Lottery / invite tokens     | entry window, draw, token issuance, bot filtering before the draw                                                                                                                      | Failcraft's own service                                                                          |
| Load balancer / API gateway | round robin, least-conn, power-of-two-choices, (peak-)EWMA, ring hash; queueing (HAProxy `maxconn`) vs overloading backends; health checks                                             | **nginx / OpenResty**; HAProxy, Envoy, Traefik, APISIX                                           |
| DNS / GSLB                  | TTL-bounded failover, resolvers ignoring TTL, health-check interval × threshold                                                                                                        | _model only_                                                                                     |

**Kubernetes**

| Box                     | Key behaviours modelled                                                                                                                                                                                                                 | Real mode                                                                                                                                 |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Cluster / nodes         | allocatable capacity, Pending pods; node autoscaling lead time (Karpenter ~45–90 s, Cluster Autoscaler 3–5 min)                                                                                                                         | **kind** (auto-created); k3d; BYO local clusters. Node autoscalers _model only_; real mode imitates them with fixed nodes + ResourceQuota |
| Deployment (group)      | Wraps a service box, e.g. checkout × 3 pods, drawn as a group around it as in the mockup. Replicas, requests/limits, rolling update (25% surge/unavailable) capacity dip, new ReplicaSet smaller than HPA-scaled old one, preStop drain | Kubernetes; **Argo Rollouts** (canary / blue-green). On the Docker target, a group means container replicas                               |
| Autoscaler              | exact HPA rules (15 s loop, 10% tolerance, max(+100%, +4 pods) per step, 300 s scale-down window, unready pods count as 0%, metric staleness, pod startup phases); KEDA on Kafka lag (partition ceiling, scale-from-zero cold start)    | **HPA + metrics-server**, **KEDA**                                                                                                        |
| Health probes           | liveness probe that checks the DB → restart storm; 1 s timeout; no startup probe; CrashLoopBackOff 10 s→300 s                                                                                                                           | Toggles in Failcraft services                                                                                                             |
| Gateway                 | Gateway API routing, retries                                                                                                                                                                                                            | **Envoy Gateway**; Traefik                                                                                                                |
| Service mesh (optional) | retries, outlier ejection, connection-pool limits, sidecar concurrency limit (GitHub, Aug 2026)                                                                                                                                         | **Istio ambient** (full profile only)                                                                                                     |
| Chaos                   | pod kill, network latency/loss/reset, partitions                                                                                                                                                                                        | **Toxiproxy** (all targets); Chaos Mesh (k8s)                                                                                             |

**Services**

| Box                   | Key behaviours modelled                                                                                                                                                                                                                                                                              | Real mode                                                                                   |
| --------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| Checkout              | executes the stock strategy set on the connected stock store; idempotency on/off, per-user limit, client resilience (timeouts, retry budget, circuit breaker, adaptive concurrency, hedging), connection pool                                                                                        | **Failcraft checkout service (Go)**. Java (Spring Boot 4) runtime option **later**          |
| Worker                | queue consumption, crash mid-job, poison messages, idempotent vs non-idempotent consumers                                                                                                                                                                                                            | Failcraft worker (Go)                                                                       |
| Payment gateway       | Stripe-style idempotency (first response stored incl. 500s); webhooks duplicated, out of order, delayed by days; authorise vs capture; Adyen pending; Razorpay late authorisation and auto-refund; UPI pending + status checks (NPCI timings); unknown outcome; latency/decline/5xx/429/outage knobs | **fakepay**: Failcraft's own fake provider. stripe-mock, Prism and similar can't model this |
| Reservation expiry    | releases unpaid holds; late payment after expiry → refund path                                                                                                                                                                                                                                       | Failcraft service                                                                           |
| Outbox relay / CDC    | poll interval vs DB load; CDC lag; WAL retention fills disk when the connector is down; duplicates after restart                                                                                                                                                                                     | **Failcraft polling relay**; Debezium Server                                                |
| Reconciler            | repairs cache↔DB drift and payment↔order mismatches; schedule vs drift window                                                                                                                                                                                                                        | Failcraft service                                                                           |
| Order saga (optional) | task-queue backlog, worker slot saturation, retries hammering a down provider                                                                                                                                                                                                                        | **Temporal** dev server                                                                     |

**Data**

| Box                         | Key behaviours modelled                                                                                                                                                                                                                                                                                                              | Real mode                                                                                                                                    |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------- |
| Postgres                    | READ COMMITTED re-check vs REPEATABLE READ/SERIALIZABLE 40001; `FOR UPDATE` / `SKIP LOCKED` / `NOWAIT`; `max_connections`; process per connection; hot-row lock queue; read replicas with lag; failover losing async commits                                                                                                         | **PostgreSQL 18/19**; HA: **Patroni** (Docker), **CloudNativePG** (k8s)                                                                      |
| MySQL                       | REPEATABLE READ default; gap/next-key locks and deadlocks; naive RMW **silently loses updates**; deadlock-detection slowdown (>200 waiters treated as deadlock)                                                                                                                                                                      | **MySQL 9.7 LTS**; MariaDB toggle later                                                                                                      |
| Distributed SQL             | hot row on one Raft leader or one shard; conflicts and retries; timestamp-service dependency                                                                                                                                                                                                                                         | **YugabyteDB**, **TiDB**; Vitess, CockroachDB (opt-in). Aurora, Aurora DSQL, Spanner _model only_                                            |
| Connection pooler           | pool wait, transaction-mode breakages (SET, session advisory locks…), connection pinning                                                                                                                                                                                                                                             | **PgBouncer**; ProxySQL (MySQL). RDS Proxy _model only_                                                                                      |
| Cache / KV                  | single-threaded execution (a slow Lua script stalls everyone); hot key on one cluster slot; failover loses confirmed writes; eviction deletes stock keys; Memcached `decr` clamps at 0                                                                                                                                               | **Valkey 9.1**; Redis 8 (same box); Memcached (page cache). Dragonfly opt-in later                                                           |
| NoSQL                       | DynamoDB ~1,000 writes/s per item → bucketed counters; Cassandra LWT collapse; Aerospike AP lost updates                                                                                                                                                                                                                             | _Model_, plus DynamoDB Local for API semantics                                                                                               |
| Stream / queue              | **Kafka:** partitions, hot partition, rebalance stalls (classic vs KIP-848), lag, idempotent producer / transactions, share groups. **RabbitMQ:** delivery limit, prefetch, publisher confirms, memory alarm. **NATS JetStream:** AckWait, MaxAckPending. **Redis Streams:** PEL / XAUTOCLAIM. **SQS semantics:** visibility timeout | **Kafka 4.4** (stream default), **RabbitMQ 4.4** (queue default), NATS, Redis Streams, ElasticMQ; RocketMQ and Pulsar later; Redpanda opt-in |
| Locks (strategy, not a box) | Redis `SET NX PX` (Redlock pitfalls: GC pause plus expiry, no fencing token), Postgres advisory locks, `FOR UPDATE`                                                                                                                                                                                                                  | Via the Valkey/Postgres boxes                                                                                                                |

**The stock strategy lives on the stock store.** It is a setting of whichever box plays the _stock-store_ role (Postgres, MySQL, distributed SQL, Valkey/Redis, DynamoDB model), as in the mockup's inspector. This covers presets 1–8 and the lock strategies. The inspector offers only strategies that store supports (§7.7).

**Observability (real mode):** OpenTelemetry Collector → `grafana/otel-lgtm` (Prometheus, Tempo, Loki, Pyroscope, Grafana). Failcraft's UI carries the lesson; Grafana is for deep dives through deep links. Lite profile later: OpenObserve or Jaeger v2.

### 7.4 Cross-cutting scenario controls

- Stock, SKUs, per-user limit.
- Buyer count and arrival pattern: spike, waves, ramp, or the pre-queue at the start.
- Bot share and retry policy.
- Payment latency/failure vs reservation TTL.
- Idempotency on/off.
- Cache-stampede protection (leases / XFetch) on/off.
- **Fault timeline:** schedule faults at virtual times, e.g. "Postgres failover at t = 5 s", "worker crash at t = 3 s".

### 7.5 Correctness checks

These are computed from ground truth in the model, and from the request ledger plus final database state in real mode. The definitions are **shared code** (§8.4).

| Check                      | Definition                                                                                                                                                            |
| -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Oversold                   | Units in confirmed orders minus available stock (initial + replenished), floored at 0, per SKU                                                                        |
| Undersold (false sold-out) | "Sold out" rejections issued while stock was actually available. In real mode, estimated as min(units unsold at end, sold-out rejections) and labelled as an estimate |
| Duplicate orders           | More than one confirmed order for one idempotency key / purchase intent                                                                                               |
| Per-user limit             | Buyers holding more than the limit                                                                                                                                    |
| Payment ↔ order            | Captured payments with no order; confirmed orders with no successful payment; double captures                                                                         |
| Fairness                   | Share of successful buyers whose first-arrival rank fell within the first _stock_ unique arrivals                                                                     |

Each failing check stores **witnesses**: the IDs of the minimal events that caused it, which feed "Why it oversold". In the exact engine these are exact. Flow-engine checks are **estimates** with stated uncertainty.

Service metrics are shown alongside but are not correctness checks: p50/p95/p99 latency, goodput, error rate, queue depth, consumer lag, pool wait, lock waits, CPU per pod, and pods ready.

### 7.6 Scenario library (initial)

From research; sources are in `docs/research/`:

- Alibaba 2012 oversell, and the 2013 fix
- Shopify / Kylie Cosmetics flash sale (2016) and the fair queue
- Shopify inventory reservations (2026)
- Amazon Lightning Deals (15-minute hold, waitlist)
- Ticketmaster Eras Tour presale (2022): bots, codes, queue
- Flipkart × Xiaomi Mi3 (2014): 2.4 s sell-out, clock skew
- Nike SNKRS draw
- GitHub availability incidents, August 2026: sidecar concurrency limit; deploy shrinking headroom
- Zalando Black Friday: minimum replicas 6→60 overloading Cassandra connections
- Shopify BFCM over-provisioning instead of autoscaling
- Uber retry storms (2026)
- "Liveness probes are dangerous" (Zalando)

Story pages state facts with links to primary sources. They use no company logos, add a "not affiliated" note, and are never presented as exact reproductions of a company's systems.

### 7.7 Valid designs and supported combinations

**Typed roles.** Every box exposes typed ports, for example `http-in`/`http-out`, `stock-store`, `order-store`, `cache`, `queue-producer`/`queue-consumer`, `lock-backend`, `ratelimit-backend` and `payment-provider`. Connections are allowed only between compatible roles. The editor validates while you edit and explains why a connection is invalid.

**Capability matrix.**

- Each strategy declares the capabilities it needs. For example, `SKIP LOCKED` needs row locks with skip-locked support, and a Lua reservation needs a key-value store with scripting.
- Each store declares what it supports.
- The inspector offers only compatible strategies.
- The builder fills in the matrix from vendor docs.

**What must run where:**

| Mode                   | Must support                                                                                                                                                                                                                                                                                                                                                        |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Exact and flow engines | Every valid design                                                                                                                                                                                                                                                                                                                                                  |
| Real mode              | First, presets 1–10 plus named swaps (list below). After that, any other valid design runs for real when every box and strategy in it has a real implementation. Otherwise the CLI labels it "simulation only" and names the missing pieces. This was the trade-off the owner accepted with option C: real mode covers the presets first, and custom designs follow |

Named swaps:

- **Stock store:** Postgres ↔ MySQL ↔ distributed SQL ↔ Valkey/Redis, where the strategy allows.
- **Queue:** Kafka ↔ RabbitMQ ↔ NATS ↔ Redis Streams.
- **Cache:** Valkey ↔ Redis.
- **Load balancer:** nginx ↔ HAProxy ↔ Envoy ↔ Traefik ↔ APISIX.

**Faults target roles, not box instances.** For example, "the stock store fails over at t = 5 s". One fault timeline then applies to both designs being compared.

**Target and platform applicability:**

- **Kubernetes-only boxes** (HPA, KEDA, probes, Argo Rollouts, Istio, Chaos Mesh, CloudNativePG) run only on the Kubernetes target. Elsewhere they are model-only.
- **Everything else** runs on all three targets.
- **Images without arm64 builds,** such as Vitess, are marked unavailable on Apple Silicon unless the user opts into emulation, which comes with a warning.
- **Windows** means WSL2.

---

## 8. Platform architecture

### 8.1 System overview

```
            ┌──────────────────────── Live site (Vercel, static) ───────────────────────┐
            │ Next.js static export  ── React UI ──▶ Web Worker ──▶ engine.wasm (Rust)   │
            │ IndexedDB (designs, runs, profiles) · URL share links · embeds · reports   │
            └────────────────────────────────────────────────────────────────────────────┘

 User machine ──────────────────────────────────────────────────────────────────────────────
  failcraft CLI (Go, single binary)
   ├─ serves the same web UI (embedded static export) on 127.0.0.1 with session token
   ├─ local API (REST + SSE/WebSocket) → UI shows real data with the same components
   ├─ wazero → engine.wasi (same Rust code): buyer schedule, correctness checks, metric names
   ├─ targets: Docker Compose │ own local instances (DSNs) │ local Kubernetes (kind / BYO)
   ├─ traffic generator (Go, open-model, per-request ledger, HDR histograms)
   ├─ faults: Toxiproxy · Docker API · Kubernetes API · Chaos Mesh (k8s)
   └─ observability: OTel Collector → grafana/otel-lgtm
  Containers started on demand: Postgres, PgBouncer, Valkey, Kafka, RabbitMQ, fakepay, checkout…
```

### 8.2 Repository layout (proposal)

One monorepo:

```
failcraft/
  apps/web/                 Next.js app: live site + local UI build
  engine/                   Rust: engine-core (DES kernel, RNG, time, metrics, witnesses),
                            engine-flow (fluid/queueing solver), bindings-wasm, bindings-wasi
  schema/                   Rust types (serde) → generated JSON Schema + TypeScript types
  sims/flashsale/
    model/                  Rust crate: boxes (exact + flow), presets, checks, scenarios
    ui/                     TS package: box visuals, inspector metadata, scenario metadata
    real/                   service specs, Compose/Helm templates, Grafana dashboards
    content/                stories and docs (MDX)
  services/                 Go reference services: checkout, worker, waitingroom, lottery,
                            fakepay, outbox, expiry, reconciler (+ edge configs)
  cli/                      Go CLI (cmd/failcraft, internal/...)
  packages/                 shared TS: ui kit (shadcn-based), engine-client, schema-ts
  docs/                     research, mockups, design notes
  DESIGN.md                 UI design system for contributors/agents (created during build)
  2026-11-29-failcraft-design.md   this document
```

Adding a simulation means adding a `sims/<name>/` folder, plus any new shared services.

### 8.3 Simulation contract (in-repo plugins)

Plugins live only in the main repo; the owner decided this. The interface is internal and may change freely; there is no public-API stability promise. A simulation provides:

1. **Manifest:** id, name, version, schema versions, engine compatibility.
2. **Domain and scenario schema:** Rust types that generate JSON Schema (UI forms, validation in Go) and TypeScript types.
3. **Boxes:** each with an exact model, a flow model, parameters (with defaults and their source, e.g. "docs", "benchmark", "calibrated"), UI metadata (icon, inspector layout), and an optional real-mode service spec.
4. **Presets and scenarios,** linked to stories.
5. **Correctness checks,** with witness extraction.
6. **Metric definitions:** names and units shared by the model and real mode, so one UI renders both.
7. **Real-mode bundle:** service specs (image, ports, env, health check, resources, dependencies, config templates), dashboards, and DB schema/migrations for the reference services.
8. **Content:** stories and box reference docs (MDX).

### 8.4 Simulation engines (Rust → WebAssembly)

The owner chose Rust over TypeScript for speed (roughly 3–5×), memory, and bit-identical results across browsers.

The engine compiles to two targets from the same code:

- `wasm32-unknown-unknown` with wasm-bindgen, for the browser (run in a Web Worker);
- a WASI build, run by the CLI through **wazero** (pure Go, no cgo).

**No Rust server exists.** The `.wasm` file is a static asset on Vercel and inside the CLI binary.

**Exact engine (discrete-event)**

- Event queue: a binary heap keyed on (virtual time, sequence number).
- Virtual time: integer nanoseconds (u64) **(proposal)**.
- RNG: a seeded PRNG, e.g. PCG or xoshiro, with **independent streams per entity/box**. Adding or changing one box must not shift random draws elsewhere ("common random numbers"). This keeps design comparisons fair.
- Distributions use deterministic math (the `libm` crate). No platform math.
- Box models are state machines processing events: requests, lock acquire/release, pool checkout, broker partitions, pod lifecycle, HPA control loop, and so on.
- Tracks every request. Holds aggregated metrics per time bucket, witnesses for violations, and a bounded per-entity trace buffer for drill-down (e.g. all events on `sku_42`).
- Target: up to about **1M buyers per run**.

**Flow engine (giant scale)**

- Treats traffic as rates through boxes, using fluid/queueing approximations (time-stepped ODEs).
- Outputs per-box throughput, utilisation, queue length, approximate latency percentiles, and **estimated** violation counts, e.g. expected lost updates from the race-window probability, with uncertainty.
- Every box needs a flow model. Exact algorithms are left to the builder, under the validation requirement below.

**Cross-validation**

- Automated tests run both engines on overlapping scales (about 100k–1M buyers) for every preset.
- Tolerances are defined per metric. The UI can show "exact vs flow" agreement for a scenario.

**Determinism rules**

- Integer time.
- No hash-map iteration order in logic, or use ordered maps.
- No platform floats from transcendental functions.
- The engine version is embedded in every run, share link and run file.
- **(proposal)** The site keeps previous engine builds at versioned paths (`/engine/<version>/engine.wasm`), so old links replay exactly. A link from an unavailable version offers "re-run with the current engine".

**Streaming to the UI**

- The worker returns batched updates (metrics buckets, sampled token positions, event pages) through transferable `ArrayBuffer`s.
- No SharedArrayBuffer, which would require COOP/COEP headers that break embeds.

**Performance targets (proposal)**

| Target                       | Budget                                                                                          |
| ---------------------------- | ----------------------------------------------------------------------------------------------- |
| Default 2,000-buyer scenario | < 200 ms on a mid-range laptop                                                                  |
| 1M buyers, exact engine      | ≤ 10 s on an Apple M1/M2-class laptop, with bounded memory (aggregate, don't store every event) |
| Any scenario, flow engine    | ≤ 2 s                                                                                           |
| Canvas                       | 60 fps with up to ~5k visible tokens; beyond that, one dot represents N requests                |
| Bundle                       | Initial JS ≤ 300 KB gzipped; engine ≤ 1.5 MB gzipped, loaded when the workspace opens           |

### 8.5 Data formats

All formats are defined once as Rust types and generate JSON Schema and TypeScript. Each carries a `schemaVersion`, with migrations for old versions.

| Format                  | Contents                                                                                                                                                                                                                                                                                 |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Design file**         | Boxes, connections, settings, layout positions                                                                                                                                                                                                                                           |
| **Scenario**            | Domain parameters, arrival process, behaviours, fault timeline                                                                                                                                                                                                                           |
| **Run file**            | Design + scenario + seed + engine version + mode. Results: metric buckets, HDR latency histograms, checks with witnesses, sampled events. Real runs add the environment description (target, versions, host info), calibration profile reference, and request-ledger summary. Compressed |
| **Calibration profile** | Per-component measured parameters with method, date and machine description                                                                                                                                                                                                              |
| **Share link**          | Design + scenario + seed + engine version, compressed with the browser's built-in `CompressionStream`, base64url, in the URL **fragment** (never sent to a server). Results are recomputed on open. Designs too large for a URL fall back to "export file"                               |

### 8.6 Web app

- **Framework:** Next.js with static export **(proposal)**.
  - Pre-rendered landing, story and docs pages for SEO.
  - Client-only workspace.
  - The same export is embedded in the CLI for the local UI.
  - No server features (no server actions, ISR or route handlers in the core product).
- **UI:** shadcn/ui (Radix) + Tailwind CSS v4 + Geist Sans/Mono (SIL OFL) + Failcraft tokens.
  - **Look:** Vercel/Geist-inspired, **dark by default**, **cyan accent** (`#22d3ee` on dark).
  - **Colour rules:** red, green and amber are reserved for fail, pass and warn.
  - **Sizes:** base 14px, title 32px, stat values 32px, buttons 40px, card radius 12px, borders drawn as 1px shadows. See the mockup.
  - **Brand:** no Vercel logos or trade dress. Failcraft has its own mark.
  - A root `DESIGN.md` records the tokens and rules for contributors and agents. It is derived from mockup v2 and the Geist docs (`https://vercel.com/geist/<page>.md`).
- **Diagram:** React Flow (HTML nodes, like the mockup), with a PixiJS (WebGL) overlay for animated request tokens **(proposal)**.
- **Charts:** uPlot for live time series, visx/D3 for custom charts **(proposal)**. Follow the dataviz guidance when building charts.
- **State:** a small UI store. Engine state lives in the worker, behind a typed message protocol.
- **Storage:** IndexedDB (via Dexie) for designs, runs and profiles **(proposal)**. No accounts.
- **Docs and stories:** Fumadocs (MDX) inside the same app **(proposal)**.
- **Reports:** Markdown export, and PDF via browser print-to-PDF with print styles **(proposal)**. Contents: scenario, diagram (SVG), metrics, charts, checks, causal events, sources.
- **Embeds:** `/embed` route with a minimal player. Respects `prefers-reduced-motion`.
- **Experiments:** pick one or two parameters and their ranges, run N points in parallel workers (`navigator.hardwareConcurrency`), chart the chosen metrics, export CSV. Experiments use the modelled engines. Real mode supports single runs and "repeat N" for variance **(proposal)**.
- **Compare:** two to four runs, any mix of exact, flow and real. Shows metric diffs, overlaid charts and check differences, and warns when seeds or scenarios differ.
- **Analytics:** cookieless Vercel Web Analytics on the live site only **(proposal; owner may veto)**. No CLI telemetry.
- **Browsers:** the latest two versions of Chrome, Edge, Firefox and Safari.
- **Accessibility:** keyboard-operable workspace, visible focus, text labels on status (not colour alone), reduced motion. Audit with the installed `web-design-guidelines` skill. Build components following the installed `building-components` skill.

### 8.7 Real mode: CLI (Go)

**Commands (proposal; names may evolve)**

- `failcraft up <sim> [--design …] [--target docker|k8s] [--postgres DSN] [--valkey DSN] …`
- `failcraft run`
- `failcraft ui`
- `failcraft down [--purge]`
- `failcraft prune`
- `failcraft calibrate`
- `failcraft doctor` (preflight report)
- `failcraft export`
- `failcraft list`

**Rendering**

- Each box's service spec, plus the design, produces either a generated **Compose** file or a **Helm chart / manifests**.
- Only boxes in the design are started.
- Boxes with no real counterpart are swapped for their stand-in (e.g. Varnish for a CDN) or flagged "simulation only", in which case the CLI asks the user to swap them before running.

**Preflight**

- Docker available.
- RAM/CPU vs the design's estimate (warn or refuse).
- Image download size.
- Ports.
- For Kubernetes: metrics API, LoadBalancer or Gateway, default StorageClass, allocatable RAM, cgroup v2.

**Targets**

- **Docker:** Compose v2, either through the CLI or the compose-go library (builder decides). Images are pinned by digest. OSI-licensed images by default; source-available ones only via opt-in profiles.
- **Own local instances:** connection strings replace the matching containers.
  - Only localhost or private addresses are allowed by default.
  - Failcraft creates its **own schema/database** (e.g. `failcraft_flashsale`) and never touches other data.
  - It shows what it will create and asks to confirm.
  - `--purge` drops it.
- **Local Kubernetes:**
  - Default: the CLI creates a **kind** cluster (kind and Helm used as Go libraries, so there is nothing extra to install). Add-ons: cloud-provider-kind and metrics-server; Envoy Gateway; plus KEDA, Argo Rollouts, Chaos Mesh, Istio ambient, CloudNativePG or Strimzi when the design needs them.
  - Bring-your-own clusters: k3d, OrbStack, Docker Desktop, Rancher Desktop, Colima, minikube.
  - **Context guard:** refuse unless the current context is recognisably local (known local context names, or an API server on localhost or the Docker host). An explicit override flag requires typed confirmation.

**Traffic generator (Go)**

- **Same buyers as the model:** it gets the buyer schedule (arrival times, IDs, behaviour profile, retry plans, idempotency keys) from the engine through wazero, using the same seed.
- **Open-model scheduling:** latency is measured from the _intended_ send time, which avoids coordinated omission.
- **Records:** HDR histograms, and a **per-request ledger** (request ID, buyer, key, intended/actual time, response, latency).
- Streams live to the UI.
- Runs **outside** the cluster or containers under test.
- Fails the run if it can't keep up with the schedule; it never silently drops requests.

**Faults**

- Toxiproxy sits between services. The CLI wires the connections through proxies.
- Docker API: pause, kill, restart.
- Kubernetes API: delete pod, scale, cordon.
- Chaos Mesh on k8s.
- The scenario's fault timeline drives all of these.

**Results and checks**

- After a run, the CLI reads final DB state (orders, stock, payments) and combines it with the ledger.
- The **same Rust correctness checks** run through wazero, so definitions are identical to modelled runs.
- Service metrics come from Prometheus (a fixed set of queries) and the generator. They are normalised to the shared metric names.

**Local API and UI**

- The CLI serves the embedded web export and a REST + SSE/WebSocket API on `127.0.0.1` at a random port.
- Security:
  - a per-session secret token in the URL, then a cookie;
  - **Host and Origin header checks** (protects against DNS rebinding);
  - no permissive CORS;
  - CSRF protection on state-changing calls.
- Reason: this API can control Docker, so no website may reach it.

**Laptop profiles**

| Profile  | Contents                                                                                 | RAM        | Machine |
| -------- | ---------------------------------------------------------------------------------------- | ---------- | ------- |
| **Lean** | 1-node kind or Compose, Go services, Postgres, Valkey, one broker, Grafana               | ≈ 5–7 GB   | 16 GB   |
| **Full** | 3-node kind, Istio, KEDA, Argo Rollouts, Chaos Mesh, Kafka, Temporal, JVM services later | ≈ 10–14 GB | 32 GB   |

- Only one distributed SQL database at a time on 16 GB.
- The CLI warns before exceeding what is available.

**Distribution:** GoReleaser binaries for macOS, Linux and Windows; a Homebrew tap; an install script; `go install` from the repo.

### 8.8 Reference services (Go)

- **Services:**
  - **checkout:** all stock strategies, idempotency, per-user limit, resilience via failsafe-go, pgx v5 for Postgres, MySQL driver, Valkey client, Kafka/RabbitMQ/NATS producers.
  - **worker**
  - **waitingroom**
  - **lottery**
  - **fakepay:** the payment state machine (§7.3)
  - **outbox relay**
  - **reservation expiry**
  - **reconciler**
  - plus edge configs for nginx/OpenResty, Varnish, Envoy and CrowdSec.
- **Every service:**
  - configured from the design: strategy, pool sizes, timeouts, probe toggles such as "liveness checks DB";
  - exports OpenTelemetry;
  - exposes health/readiness endpoints;
  - has an admin endpoint for state snapshots used by checks.
- **fakepay and the model:** fakepay behaviour is specified once. Conformance test vectors run against both the Rust model and the Go service. The same applies to checkout strategies where the behaviour is deterministic.
- **Java option (later):** a Spring Boot 4 checkout as an alternative runtime, to teach virtual-thread pinning, HikariCP choke and JIT warm-up vs HPA.

### 8.9 Calibration

- `failcraft calibrate` runs micro-benchmarks for each component on the user's machine, for example:
  - Postgres conditional-update latency vs concurrency;
  - lock-hold times;
  - Valkey op/Lua latency;
  - Kafka produce/consume latency;
  - RabbitMQ publish/ack;
  - pod startup on the local cluster;
  - fakepay overhead.
- Output: a **profile file**, which can be imported into the live site or the local UI.
- Default profiles ship with the site. They are labelled "from published benchmarks/docs" with sources.
- After every real run, the UI shows **predicted vs measured** with an accuracy score per metric.
- Method: calibrate on isolated components, validate on the whole system.

**Definition of done for real mode (owner decision: qualitative).** Real mode is done when each preset's key effect reproduces on real infrastructure on a 16 GB laptop:

| Preset | Must reproduce                                                       |
| ------ | -------------------------------------------------------------------- |
| #1     | Oversells                                                            |
| #2     | Throughput collapses as concurrency rises                            |
| #3     | Retry storm                                                          |
| #4     | Never oversells                                                      |
| #6     | No oversell and no single hot lock                                   |
| #7     | False "sold out"                                                     |
| #8     | Loses confirmed writes on failover; the reconciler repairs the drift |
| #9     | Fairness differs by queue mode                                       |
| #10    | Demand is decoupled from inventory                                   |

- Predicted-vs-measured accuracy is **always shown** in the UI and **tracked** in the nightly job.
- Accuracy is **not a pass/fail gate**. There are no numeric accuracy targets.

---

## 9. Quality strategy (proposal)

- **Rust:**
  - unit tests;
  - property-based tests (proptest) for invariants;
  - **determinism tests:** same seed gives the same result hash, across native and wasm builds, checked in CI on several browsers via Playwright;
  - cross-engine validation suite;
  - criterion benchmarks with performance budgets.
- **TypeScript:** Vitest; Playwright end-to-end tests and visual regression against the approved look; accessibility checks.
- **Go:**
  - unit tests;
  - integration tests on real containers (Testcontainers);
  - conformance vectors (fakepay, checkout strategies);
  - a kind-based CI job for the Kubernetes target.
- **Real-vs-model regression:** a nightly CI job runs a reference scenario in real mode on Linux runners. It **tracks** model accuracy over time but is not a gate (§8.9). It **does** fail if a preset's key effect stops reproducing.
- **Lint:** Biome, clippy + rustfmt, golangci-lint.

## 10. Security and safety

- **Local CLI API:** hardened as in §8.7.
- **Targets:**
  - Kubernetes context guard;
  - local-only DSNs by default;
  - a dedicated schema for own instances;
  - confirmations before creating anything;
  - `--purge` cleanup.
- **Supply chain:** images pinned by digest; Renovate for updates; CodeQL; signed releases (GoReleaser + cosign) **(proposal)**.
- **Live site:**
  - strict Content-Security-Policy;
  - share links carry no secrets;
  - imported run/design files are validated against the schema before use;
  - embeds are sandbox-friendly.
- **No telemetry from the CLI.**

## 11. Open source and project operations

- **Licence:** Apache-2.0. Includes a `CONTRIBUTING.md` with "how to add a simulation / a smart box", a code of conduct, and issue templates.
- **Monorepo tooling (proposal):** pnpm + Turborepo, a Cargo workspace, a Go workspace, and a `Makefile` for common commands.
- **CI/CD:**
  - GitHub Actions;
  - Vercel preview deployment per PR;
  - release-please for versions and changelogs;
  - GoReleaser + Homebrew tap for the CLI.
- **Docs:** live at `/docs`, versioned with releases.

## 12. Suggested build order

The scope is complete; this is only an order. The implementation plan refines it.

1. **Foundations:** repo, schemas, engine core (time, RNG streams, event queue), determinism harness, web shell with design system and `DESIGN.md`.
2. **Exact engine + core FlashSale boxes** (buyers, LB, checkout, Postgres, pooler, Valkey, payment). Workspace UI: diagram, run, timeline, metrics, causal events, checks.
3. **Presets 1–10, stories, scenario library, share links, compare, docs.**
4. **Flow engine + cross-validation,** and giant-scale scenarios.
5. **Real mode on Docker:**
   - CLI;
   - reference services, fakepay and the traffic generator;
   - wazero checks;
   - local UI;
   - observability.
6. **Calibration** and predicted-vs-measured.
7. **Kubernetes target:** kind, HPA, probes, rolling updates, KEDA, Argo Rollouts, Chaos Mesh, Envoy Gateway, Istio ambient.
8. **Catalogue breadth.** Defaults land in steps 2–7. Every alternative in §7.3 that isn't marked "later" is in scope and lands here:
   - **Data:** MySQL, ProxySQL, HA (Patroni, CloudNativePG), YugabyteDB, TiDB, Vitess and CockroachDB (opt-in), Memcached, DynamoDB Local.
   - **Messaging:** Kafka, RabbitMQ, NATS, Redis Streams, ElasticMQ, Redpanda (opt-in).
   - **Debezium; Temporal.**
   - **Edge:** Varnish, nginx `proxy_cache`, CrowdSec, ModSecurity + CRS, rate limiters (nginx, Envoy global, APISIX, HAProxy), waiting room, lottery, and the load-balancer/gateway alternatives (HAProxy, Envoy, Traefik, APISIX).
9. **Experiments, reports, embeds.**
10. **Launch polish:** performance budgets, accessibility audit, SEO, docs, release pipeline, Java runtime (later).

**Launch timing.** The owner decides when the live site goes public; there is no fixed date. Keep the site deployable after every milestone (Vercel previews), so it can launch at any point.

**Parallel work.** If several builders or agents work at once, fix the shared contracts first: schemas, metric names, the worker message protocol, and conformance test vectors. After that, the Rust engine, the web UI and the Go real-mode work can proceed in parallel.

---

## 13. Approaches considered (decision log)

| Decision             | Options considered                                                                                          | Chosen                                                                                       | Why                                                                                                                      |
| -------------------- | ----------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| First simulation     | FlashSale Lab, Commerce Reality Lab, Dispatch Arena                                                         | **FlashSale Lab**                                                                            | Smallest domain to finish, most developer-relevant, fits real mode naturally. The others come later on the same platform |
| Audience             | Everyone in tech, juniors, experienced engineers                                                            | **Experienced engineers**                                                                    | Owner's choice; dense pro tool, no tutorials                                                                             |
| Where things run     | Hosted real sandboxes vs browser-only site + local real mode                                                | **Browser-only live site on Vercel; real mode local via open-source CLI**                    | No backend cost or security burden; Vercel can't run long servers                                                        |
| Real-mode scope      | Our designs on real infra / user's own API (challenge) / both                                               | **Our designs on real infra**; challenge mode deferred                                       | Owner deferred challenge mode                                                                                            |
| Own infra meaning    | Point at existing services / deploy whole stack to their cluster                                            | **Docker + own _local_ instances + _local_ Kubernetes**                                      | Owner: never prod/UAT; local clusters only                                                                               |
| Architecture editing | A fixed presets + knobs / B freeform generic boxes / C presets as editable starting points from smart boxes | **C**                                                                                        | Freedom _and_ correctness detection (generic boxes can't detect oversells)                                               |
| Real-mode UI         | CLI serves local UI / live site connects to localhost / terminal only                                       | **CLI serves the same UI locally + run files viewable on live site**                         | Browsers restrict public sites → localhost; works offline; one codebase                                                  |
| Saving and sharing   | No accounts / accounts + cloud / no accounts + GitHub community library                                     | **No accounts** (browser storage, links, files)                                              | No backend                                                                                                               |
| Scale                | Exact only / exact + flow / exact now, flow later                                                           | **Exact + flow engines**                                                                     | Owner: "we need everything"                                                                                              |
| Plugins              | In-repo only / runtime third-party / in-repo now, runtime later                                             | **In-repo only**                                                                             | Owner's choice; avoids running strangers' code                                                                           |
| Extras               | AI helper, experiments, reports, embeds, presentation mode, headless                                        | **Experiments, reports, embeds**                                                             | Owner cut AI helper, presentation mode, headless                                                                         |
| Licence              | MIT, Apache-2.0, AGPL-3.0                                                                                   | **Apache-2.0**                                                                               | Reach, corporate friendliness, patent grant                                                                              |
| Look                 | Several accents and themes                                                                                  | **Vercel/Geist-inspired, dark default, cyan accent, larger Vercel-style sizing (mockup v2)** | Owner rejected v1 (too small) and approved v2                                                                            |
| Engine language      | TypeScript / Rust→WASM                                                                                      | **Rust→WASM**                                                                                | Speed, memory, cross-browser determinism; no hosting difference (static file)                                            |
| Name                 | Racelab (vercel.app taken), Richter, Shaketable, Thunderherd, Failcraft…                                    | **Failcraft**                                                                                | Owner's choice; free on vercel.app and .dev                                                                              |
| Component catalogue  | —                                                                                                           | **§7.3, researched**                                                                         | Owner asked for research-backed tech; approved                                                                           |
| Calibration          | —                                                                                                           | **Per-component micro-benchmarks → profile → predicted vs measured**                         | Proposed; owner did not object                                                                                           |

## 14. Glossary

| Term                  | Meaning                                                                                           |
| --------------------- | ------------------------------------------------------------------------------------------------- |
| Exact engine          | Discrete-event simulation that tracks every request                                               |
| Flow engine           | Rate-based approximation for giant scale; produces estimates                                      |
| Witness               | The minimal events that prove a correctness violation                                             |
| Common random numbers | Independent seeded random streams per entity, so design comparisons see identical buyer behaviour |
| Open-model load       | Requests arrive on schedule regardless of responses (realistic for flash sales)                   |
| Coordinated omission  | The measurement bias when a load generator waits for slow responses before sending more           |

## 15. Decisions made by the assistant (please check)

1. File name `2026-11-29-failcraft-design.md`, keeping `DESIGN.md` for the UI design system. Approved mockups copied to `docs/mockups/`.
2. Next.js static export; shadcn/ui + Tailwind v4; React Flow + PixiJS overlay; uPlot + visx; Dexie; Fumadocs; print-to-PDF reports.
3. Rust types as the single source of truth for formats; JSON Schema + TypeScript generated from them.
4. Integer-nanosecond virtual time; per-entity RNG streams.
5. Versioned engine builds kept on the site so old share links replay exactly.
6. Performance targets (§8.4).
7. Go for the CLI and reference services; our own traffic generator instead of k6; wazero to share engine logic with the CLI.
8. Correctness check definitions (§7.5), including the real-mode undersold estimate.
9. Experiments run on modelled engines; real mode supports single runs and repeats.
10. CLI command names; local-only guards; dedicated schema for own instances.
11. Lean and full laptop profiles; OSI-only default images.
12. Cookieless Vercel Web Analytics on the live site (veto welcome); no CLI telemetry.
13. Workspace view-only on small screens.
14. Tooling: pnpm + Turborepo + Cargo + Go workspaces + `Makefile`; Biome, clippy, golangci-lint; GitHub Actions; release-please; GoReleaser + Homebrew; cosign signing; Renovate.
15. Repository layout (§8.2) and build order (§12).
16. Typed roles and a capability matrix for valid designs (§7.7).
17. The stock strategy is a setting of the stock-store box (matching the mockup). Deployment is a group around a service box.
18. Real-mode support policy: presets and named swaps first; other designs only when fully implementable, otherwise "simulation only" (§7.7).
19. Every non-"later" alternative is in scope. Kubernetes-only boxes run only on the Kubernetes target. Images without arm64 builds are unavailable on Apple Silicon unless emulation is opted into.
20. Faults target roles, so one fault timeline applies across compared designs.

## 16. Left to the builder

- Internal module boundaries, crate/package names, and exact message protocol between the worker and the UI.
- Flow-model mathematics for each box, constrained by cross-validation tolerances. The builder also defines those tolerances, per metric.
- Exact metric names and bucket sizes. Constraint: shared by modelled and real modes.
- Compose generation (CLI vs compose-go library), Helm chart structure, and add-on install mechanics.
- UI micro-interactions, empty and loading states, and the canvas interaction details, within the approved look.
- Library versions, and the binary encoding details for run files and share links.
- Exact preflight thresholds and RAM estimates per box (measure, don't guess).
- Test layout and CI matrix details.

## 17. Risks and open questions

| Risk                                                                   | Mitigation                                                                                                   |
| ---------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| **Scope is very large**                                                | Build order (§12); every milestone ships something usable on the live site                                   |
| **Flow-engine accuracy** for correctness _estimates_                   | Cross-validation suite; always label as estimates; show uncertainty                                          |
| **Browser memory** for 1M-buyer exact runs                             | Aggregate metrics, bounded traces, witness-only event retention; measure early                               |
| **Laptop measurement noise** in real mode                              | Repeat runs, report variance, record environment in the run file; calibrate before comparing                 |
| **JVM/Kafka/Istio footprints** on 16 GB laptops                        | Profiles and preflight warnings; lean defaults                                                               |
| **Engine-version drift** breaking old links                            | Versioned engine assets (§8.4)                                                                               |
| **Legal/brand** in stories                                             | Facts only, primary-source links, no logos, "not affiliated" note                                            |
| **Docker Desktop / OrbStack commercial licensing** for corporate users | Document free alternatives (Colima, Rancher Desktop, Linux Docker)                                           |
| **Research gaps**                                                      | Several RAM figures and some vendor claims were unverified (marked in `docs/research/`); verify during build |

---

## Appendix: research index

- [`docs/research/2026-11-29-research-notes.md`](docs/research/2026-11-29-research-notes.md): flash-sale case studies (Alibaba, Shopify, Amazon, Ticketmaster, Nike, Flipkart), inventory techniques, correctness concerns, scale anchors, platform tooling, prior art
- [`docs/research/2026-11-29-tech-edge.md`](docs/research/2026-11-29-tech-edge.md): CDN, load balancers, gateways, rate limiting, bot protection, waiting rooms
- [`docs/research/2026-11-29-tech-compute.md`](docs/research/2026-11-29-tech-compute.md): local Kubernetes, autoscaling, probes, mesh, deploys, chaos, runtimes, sagas, incidents
- [`docs/research/2026-11-29-tech-data.md`](docs/research/2026-11-29-tech-data.md): Postgres, MySQL, distributed SQL, replication, poolers, caches, NoSQL, licence hygiene
- [`docs/research/2026-11-29-tech-messaging.md`](docs/research/2026-11-29-tech-messaging.md): Kafka, RabbitMQ, NATS, Redis Streams, SQS stand-ins, CDC, fakepay behaviours, observability, locks
- Geist design system docs: `https://vercel.com/geist/introduction.md` (append `.md` to any page)
- Original idea notes: [`simulation_ideas/`](simulation_ideas/)
