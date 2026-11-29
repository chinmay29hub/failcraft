# Research notes (2026-11-29)

Condensed from two research passes. [P] = primary source, [S] = secondary, ⚠ = unverified.

## A. How real companies run flash sales

### Incidents / stories (good lesson material)
- **Alibaba Double 11, 2012**: inventory DB overwhelmed, "huge number" of oversells, ~2 weeks cleanup. 2013 fix: "disordered competition into orderly queue". [P] https://www.alibabacloud.com/blog/a-decade-of-evolution-of-alibabas-databases---part-1_594444
- **AliSQL hot-row patch**: per-PK queue + group update (merge N `-1` into one `-N`). ~200 → ~31,000 TPS (test). [P] https://github.com/alibaba/AliSQL/wiki/Changes-in-AliSQL-5.6.32-(2016-10-14), https://oursqlfoundation.org/blog/zongzhi-chen-interview/
- **Alibaba Cloud reference flash-sale design**: CDN static → gate counter (>600k QPS) → Redis Lua `Booked+n<=Total` (>100k QPS) → Redis list queue → worker writes DB; periodic reconcile. [P] https://www.alibabacloud.com/help/en/redis/use-cases/use-apsaradb-for-redis-to-build-a-business-system-that-can-handle-flash-sales
- **Shopify / Kylie Cosmetics 2016**: checkouts melted MySQL shards → edge leaky-bucket throttle in nginx/Lua; random polling = lottery-like unfairness → stateless fair queue via signed timestamp cookie. [P] https://shopify.engineering/surviving-flashes-of-high-write-traffic-using-scriptable-load-balancers-part-i , part-ii
- **Shopify inventory reservations (2026)**: single qty row couldn't handle contention; Redis DECR caused dual-write oversell/undersell; new design = row per unit + `SELECT … FOR UPDATE SKIP LOCKED`, pool of 1,000 rows refilled under lock, READ COMMITTED, real bottleneck was DB connections. [P] https://shopify.engineering/scaling-inventory-reservations
- **Amazon Lightning Deals**: 15-min cart hold, then waitlist. Load shedding doctrine. [P] https://aws.amazon.com/builders-library/using-load-shedding-to-avoid-overload/
- **Ticketmaster Eras Tour 2022**: 3.5B requests (4x prior peak), bots; Verified Fan codes; 10-min hold. [P] https://business.ticketmaster.com/press-release/taylor-swift-the-eras-tour-onsale-explained/
- **Queue-it / Cloudflare Waiting Room**: FIFO, random, pre-queue shuffle at start. [P] https://developers.cloudflare.com/api/resources/waiting_rooms/methods/get/
- **Nike SNKRS**: FCFS → random draw + bot filtering. [S]
- **Flipkart × Xiaomi Mi3 2014**: 20k units gone in ~2.4s, 300k+ registered; client countdown clock skew vs server. [S]
- **JD hotkey**: hot key/user detection middleware. [P-repo] https://gitee.com/jd-platform-opensource/hotkey
- ⚠ No first-party sources for Flipkart/JD/Myntra/Meesho inventory internals or Alibaba bucketing in English — teach as "common industry pattern".

### Inventory techniques
1. Naive read-modify-write — lost update → oversell.
2. `SELECT … FOR UPDATE` — correct, throughput collapses with concurrency.
3. Optimistic version column — retry storm on hot row.
4. Conditional atomic `UPDATE … WHERE stock >= q` — correct in PG READ COMMITTED (WHERE re-evaluated); 40001 under REPEATABLE READ. https://www.postgresql.org/docs/current/transaction-iso.html
5. Hot-row group commit / per-SKU queue (Alibaba).
6. Row-per-unit + SKIP LOCKED + TTL (Shopify 2026).
7. Redis DECR/Lua — fast; dual-write drift; async replication loses acked writes on failover.
8. Bucketed/sharded stock — parallel; uneven drain → false "sold out". https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/bp-partition-key-sharding.html
9. Pre-issued tokens/codes (Ticketmaster).
10. Queue-based async order creation.
11. Reservation TTL (Amazon 15m, Ticketmaster 10m).
12. Waiting room / virtual queue.
13. Lottery / draw.
14. Edge rate limit / load shedding.
15. Request coalescing / batching.

### Correctness concerns
- Idempotency keys (Stripe: store first response incl. 500s, reject key reuse w/ different params). https://docs.stripe.com/api/idempotent_requests , https://stripe.com/blog/idempotency
- Hold TTL vs payment timeout; late payment after expiry → refund path (⚠ inferred).
- Outbox pattern for dual writes. https://developer.confluent.io/courses/microservices/the-transactional-outbox-pattern/
- Reconciliation jobs.
- Bots, per-user limits.
- Retry storms; jitter; retries multiply across layers (3^5=243x). https://aws.amazon.com/builders-library/timeouts-retries-and-backoff-with-jitter/
- Cache stampede: memcache leases (17K→1.3K QPS) https://www.usenix.org/system/files/conference/nsdi13/nsdi13-final170_update.pdf ; XFetch (VLDB 2015).
- Client clock skew → server-authoritative start.

### Scale anchors
- Alibaba 2020: 583k orders/sec peak. [P]
- Shopify BFCM 2025: $5.1M/min, 80k+ checkouts/min in scale test. [P] https://shopify.engineering/bfcm-readiness-2025
- Amazon Prime Day 2025 DynamoDB: 151M req/s. [P]
- ⚠ "single-row PG ~1k TPS" blog numbers are not authoritative — measure locally.

### Recommended presets (naive → giant-grade)
1. Naive read-modify-write
2. Pessimistic FOR UPDATE
3. Optimistic + retry policy toggle
4. Conditional atomic UPDATE
5. Hot-row group commit / single coalescing writer
6. Row-per-unit + SKIP LOCKED + TTL
7. Bucketed inventory
8. Redis Lua + async queue + outbox/reconciler
9. Edge admission / waiting room (random poll, fair timestamp, FIFO, shuffled pre-queue)
10. Lottery / draw + tokens + bot filter

Cross-cutting toggles: idempotency, per-user limit, bot %, payment fail rate/latency vs hold TTL, client retry policy, cache stampede protection.

## B. Platform tooling

- **Modelled engine**: in-house TS discrete-event kernel (~200 lines: heap on (time, seq) + seeded PRNG) in a Web Worker; same code in Node. Determinism risk: `Math.log/exp` are implementation-approximated across browsers → integer time, own PRNG + math helpers, or verify replays in Node. Rust→WASM only if bit-exact or >10M events needed.
- **Load generator**: k6 (open-model arrival-rate executors; gate on `dropped_iterations == 0`). Alt: Vegeta as Go library. Locust is closed-model only; oha latency correction off by default.
- **Fault injection**: Toxiproxy (TCP proxy, REST :8474) + Docker kill/pause; netem via NET_ADMIN sidecar as advanced. Skip Chaos Mesh/Litmus (k8s-only).
- **Local runner pattern**: Go CLI wrapping docker compose (Supabase CLI, SadServers, iximiuz labctl pattern). Codecrafters-style black-box tester for user code.
- **Challenge mode safety**: localhost/private by default; public targets need ownership verification (Loader.io-style token, re-checked each run) + rate caps. https://loader.io/blog/howto/target-host-verification/
- **Observability**: OTel SDK in reference service; `grafana/otel-lgtm` all-in-one locally (~915MB, dev-only); HdrHistogram for latency; Postgres for run summaries first, ClickHouse later if needed.
- **Prior art**: PaperDraw, SysSimulator (Rust/WASM DES), Breakscale (MIT, React/TS DES), Five Nines (16-level game, concert tickets). Gap in all: no correctness grading (oversell/duplicates), no bridge to real infra. → Our differentiators: correctness grading, same scenario modelled + real, model calibrated from real runs.
- **Plugin contract**: each simulation = TS package: manifest, scenario JSON Schema, strategy registry, typed event envelope `{t, seq, type, entityId, attrs}`, metric defs, invariant graders, real-mode bundle (compose + k6 template + grader). Same event vocabulary from modelled and real modes → one UI.
- **Streaming**: SSE server→browser; WebSocket for CLI↔app control; batch events every 50–100ms.
- **Frontend**: React Flow for topology + PixiJS overlay for thousands of moving tokens (⚠ unbenchmarked combo); D3 for charts. Next.js fine for content pages; canvas client-only.
- **Languages**: TypeScript for engine/web/API; Go for CLI + runners.
