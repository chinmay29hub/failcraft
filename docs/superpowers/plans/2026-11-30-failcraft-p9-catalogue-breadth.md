# Failcraft P9: Catalogue Breadth — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every §7.3 alternative that is not marked "later" works. Each one runs in the exact engine and the flow engine. Each one with a laptop counterpart also runs in real mode (Docker, Kubernetes, own instance where the spec names one). This covers spec §12 step 8: data, messaging, Debezium, Temporal, edge, load balancers. It also adds the model-only variants (Aurora, Aurora DSQL, Spanner, RDS Proxy, Cassandra LWT, Aerospike AP, peak-EWMA). A machine-checked catalogue manifest proves that nothing is missing.

**Architecture:**

- **One manifest is the source of truth.** `testdata/flashsale/catalogue.json` lists every (box kind, technology) pair from §7.3 and the box pages. Each entry has a status (default, alternative, model only, later, out of scope), the phase that delivers it, and its opt-in and arm64 facts. Three tests read the manifest:
  - a TS test checks the box MDX frontmatter;
  - a Rust test checks the schema's tech enums and the capability matrix;
  - a Go test checks the real-mode support table.
- **The design names the technology.** Boxes with alternatives get a `tech` field. It is a snake_case enum with `#[serde(default)]` and is skipped when it holds the default, so existing designs, share links and goldens stay byte-identical. The model reads `tech` only through the capability matrix, unless the alternative has distinct behaviour (load-balancer algorithms, distributed SQL flavours, NoSQL flavours, Memcached `decr`, pooler pinning, broker delivery semantics). Those behaviours are new exact and flow models.
- **Real mode registers one renderer per (kind, tech).** Each technology lives in its own file, `cli/internal/flashsale/render_<tech>.go`, and calls `register(KindTech{…}, fn)` from `init()`. Parallel tasks therefore never edit a shared switch. Stores reuse two wire dialects:
  - **pgx:** Postgres, YugabyteDB, CockroachDB, Patroni.
  - **MySQL:** MySQL, TiDB, Vitess, ProxySQL.
  - KV and NoSQL stores reuse P6c's KV store pattern.
  - Brokers implement P6c's `queue.Producer`/`queue.Consumer`.
  - Third-party edge software is configuration only: rendered config files plus generator-side metrics.

**Tech Stack:**

| Area | Tools |
| --- | --- |
| Rust | existing toolchain 1.99.1; no new crates |
| Go 1.26 | `github.com/go-sql-driver/mysql` (MPL-2.0), `github.com/twmb/franz-go` + `kadm` (BSD-3), `github.com/nats-io/nats.go` (Apache-2.0), `github.com/aws/aws-sdk-go-v2` + `service/dynamodb` + `service/sqs` (Apache-2.0), `go.temporal.io/sdk` (MIT), `github.com/bradfitz/gomemcache` (Apache-2.0); testcontainers-go `mysql` and `kafka` modules (MIT, tests only); P6c's Valkey client for Redis 8 and Redis Streams |
| TS | Vitest, the existing `@failcraft/sim-flashsale-ui` and `@failcraft/web` packages |
| Images | see D6 (each one pinned by digest with `cmd/pin-images`) |

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §7.3 (catalogue), §7.7 (roles, capability matrix, named swaps, target and platform applicability), §12 step 8, plus §5, §8.4, §8.7, §8.9 and §10.

**Related plans:** [roadmap](2026-11-29-failcraft-roadmap.md) (P9 row), [P6a](2026-11-29-failcraft-p6a-real-mode-core.md) (real-mode conventions, rulings P6a-5…32), [P2a](2026-11-29-failcraft-p2a-flashsale-core.md) (model conventions). P2b, P2c, P2d, P5, P6b, P6c and P8 were not written when this plan was written; see "Assumed contracts".

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push (read-only `git status`/`git diff` is fine). Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Node:** every JS command, and every `make` target that calls pnpm (`cli`, `cli-assets`, `cli-web`, `e2e-real`, `ci`), runs with `PATH=/opt/homebrew/bin:$PATH` (Node 26). An RTK hook may rewrite a plain `pnpm lint`; use `make` targets or scoped `pnpm exec biome check`.
- **Kubernetes and cloud (ruling S1 plus the owner's isolation rule):**
  - Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d` or `minikube` against the owner's contexts.
  - Never read or modify `~/.kube/`, `~/.config/gcloud/` or the ambient `KUBECONFIG`.
  - Live-cluster tests run only through P8's `make k8s-it`. That target creates an **isolated kind cluster** and exports `KUBECONFIG=$(CURDIR)/tmp/kind/kubeconfig`. P9's live tests refuse to start unless `KUBECONFIG` is set, is absolute, sits under the repo's `tmp/`, and the context name starts with `kind-failcraft`.
  - An agent whose dispatch carries S1 without an explicit exception does not run `make k8s-it`. It runs the render tests and reports "live k8s: not run (S1)".
- **Images** (§5, §8.7, §10):
  - "Default container images must have OSI-approved licences. Source-available images are opt-in profiles only. Never use Bitnami images … or LocalStack."
  - Every third-party image is pinned by digest in `cli/internal/images/images.json` through `cmd/pin-images`.
  - Images without a `linux/arm64` build are "unavailable on Apple Silicon unless the user opts into emulation, which comes with a warning" (§7.7).
  - "Only one distributed SQL database at a time on 16 GB" (§8.7).
- **Only boxes in the design are started** (§8.7). A design whose (kind, tech) has no real renderer is "simulation only", and the CLI names the missing piece.
- **Determinism** (§5, §8.4):
  - integer-nanosecond time;
  - no `HashMap`/`HashSet` iteration in engine logic;
  - `libm` for transcendental maths;
  - per-box RNG streams named `box/{id}/<purpose>` (adding a box never shifts other draws);
  - no heap allocation per event in `Model::handle`;
  - every input type `deny_unknown_fields`.
- **Goldens change only with a documented reason.**
  - New `tech` fields must leave every existing golden byte-identical: `git diff --exit-code testdata/goldens/` after `make goldens`, except the new file `flashsale-catalogue.json`.
  - No P9 task bumps the engine version. Per CONTRIBUTING, a bump is needed only when an existing golden hash changes. A task whose change would alter one stops and reports (ruling P6a-27 precedent).
- **Metric IDs** look like `name{k="v",...}`, with labels sorted by key. Modelled and real modes share them. The new IDs are listed in D5, and no task invents others.
- **Error codes:** `errors_total{box,code}` uses only the P2a/P2b codes plus the two that D5 adds (`hot_row_protection`, `cas_timeout`).
- **Shared files:** `images.json`, `go.mod`/`go.sum` (both modules), `Cargo.toml`, `Makefile`, `CONTRIBUTING.md`, `.github/workflows/ci.yml` and `biome.json`.
  - Re-read them right before editing, make minimal targeted edits, and never rewrite the whole file.
  - Task 8 adds **every** new image entry and Go module up front, so the parallel Go tasks never touch `images.json` or `go.mod`.
- **Compile-safe RED (parallel Go streams share `cli/internal/flashsale`):** a failing test must fail by assertion, never by a missing symbol. Add the stub first, for example `func (r *renderer) mysql(Box) ([]stack.Service, error) { return nil, errNotYet }`, and only then the test.
- **Go tests in parallel streams** run package-scoped: `cd cli && go test -race ./internal/flashsale/... ./internal/run/...`. They never run `make go-test` or `make cli-wasm` while the Rust lane (Tasks 2–7) is active, because those rebuild the WASI engine from a crate another agent is editing.
- **Formatting:**
  - `cargo fmt -p <crate>`;
  - `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your JSON/TS paths>` (hand-written `testdata/**/*.json` must be biome-clean, ruling P6a-32);
  - Go: the golangci-lint formatters, and `make go-lint` clean for your packages.
- **Security** (installed `code-security` skill: `command-injection`, `sql-injection`, `ssrf`, `secrets`, `docker`):
  - argv-only processes;
  - parameterized SQL;
  - configs rendered inline as Compose configs, never bind-mounted host files;
  - new passwords random per stack, kept in the 0600 state file;
  - containers non-root with capabilities dropped where the image allows (`Hardened`), with every exception commented;
  - SDK endpoints (AWS SDK for DynamoDB Local and ElasticMQ) set explicitly to the stack's private address, with static fake credentials, so they never resolve a real AWS endpoint.
- **Heavy stacks** (TiDB, Vitess, YugabyteDB, CockroachDB, Patroni, Kafka, Redpanda, Temporal) never run their integration or e2e steps at the same time as another heavy stack. Each parallel stream uses its own `FAILCRAFT_PROJECT` (`failcraft-p9-a`, `-b`, `-c`).

## Review Focus

These conditions hurt a real user, and no feature test would naturally catch them. Each has a pinned test in the owning task.

1. **A load balancer or proxy retries a POST on another replica.** APISIX's upstream `retries` defaults to the number of nodes. HAProxy `retry-on`, Envoy retry policies and Traefik's retry middleware can do the same. Any of these creates purchases the model never makes, and the run would blame the design. Every LB, CDN, WAF and rate-limiter config must disable retries for POST. Tests: Task 19 `TestNoTechRetriesPOST` (rendered configs) and `TestLBSwapsNeverOversellOrRetryPOST` (ledger: at most one order per request).
2. **A source-available or amd64-only image starts without the user's explicit consent.** Examples are CockroachDB, Redpanda and DynamoDB Local (licence), and Vitess (no arm64; emulated it is slow and misleading). `up` must refuse with one line naming the flag. Tests: Task 8 `TestPreflightOptIn`, `TestPreflightArm64`.
3. **A second run on a stateful third-party service starts dirty.** Kafka offsets, NATS streams, the Redis Streams PEL, SQS in-flight messages, open Temporal workflows, Debezium offsets and its replication slot, and CDN caches carry over. Run 2's checks then judge run 1's leftovers. Tests: `Test<Tech>SecondRunStartsClean` in Tasks 9, 13–18.
4. **Own-instance targets leaking outside Failcraft's database.** A `--mysql` DSN might point at a remote host or an existing schema. A Debezium replication slot might be left on the user's own Postgres; it retains WAL until the disk fills. Expected: remote hosts are refused, only `failcraft_flashsale` is created, and `down` drops the slot. Tests: Task 9 `TestOwnMySQLRefusesRemoteHost`, `TestOwnMySQLTouchesOnlyItsDatabase`; Task 16 `TestDownDropsReplicationSlot`.
5. **A design that is too heavy for the laptop.** Examples are two distributed SQL databases on 16 GB, or TiDB plus Kafka plus Temporal. Preflight must refuse or warn before pulling gigabytes, not after Docker OOM-kills a container mid-run. Tests: Task 8 `TestPreflightOneDistributedSQL`; Task 21 `TestNamedSwapsFitProfiles`.

---

## Coverage matrix

Every box page in `sims/flashsale/content/boxes/*.mdx` (30 kinds) and every §7.3 row is listed. "P9" marks work this plan owns. P2b, P2c, P2d, P5, P6b, P6c and P8 are assumed as in "Assumed contracts". Statuses: **D** default, **A** alternative, **M** model only, **L** later (out of P9), **X** not in the spec (from the box pages or research only; out of P9).

| Kind | Exact + flow model | Real default | Alternatives (status → owner) |
| --- | --- | --- | --- |
| `buyers` | P2a; flow P5 | Failcraft generator: P6a | — |
| `bots` | P2c; P5 | generator bot profiles: P6c | — |
| `cdn` | P2c (collapsing, SWR naive/async, TTL stampede); P5 | **Varnish 9.1 → P9** | nginx `proxy_cache` A → **P9**. Cloudflare/Fastly/CloudFront M: settings of P2c's CDN toggles, so no code (P2c). Apache Traffic Server L |
| `bot_filter` | P2c; P5 | CrowdSec 1.8: P6c (preset 10) | ModSecurity + CRS 4.25 A → **P9**. Coraza via HAProxy X, Anubis X |
| `rate_limiter` | P2c; P5 | **nginx `limit_req` + Envoy global (Redis) → P9** | APISIX A → **P9**, HAProxy stick tables A → **P9**. App-level Redis limiter X |
| `waiting_room` | P2c; P5 | Failcraft service (OpenResty + Valkey): P6c | — |
| `lottery` | P2c; P5 | Failcraft service: P6c | — |
| `load_balancer` | P2a (round_robin, least_conn, p2c) + **P9** (ewma, peak_ewma, ring_hash, HAProxy-style `max_conn` queueing); P5 + **P9** flow for the new algorithms | nginx: P6a (OpenResty: P6c) | HAProxy 3.4, Envoy 1.40, Traefik 3.8, APISIX 3.21 A → **P9** |
| `dns` | P2c (model only); P5 | — (M) | — |
| `cluster` | P2d (incl. node-autoscaler lead times); P5 | kind: P8 | k3d and BYO local clusters: P8 (context guard). Karpenter / Cluster Autoscaler M: P2d |
| `deployment` | P2d; P5 | Kubernetes Deployment: P8 (Docker: container replicas, P6a) | Argo Rollouts: P8 |
| `autoscaler` | P2d; P5 | HPA + metrics-server: P8 | KEDA: P8. VPA X |
| `health_probes` | P2d; P5 | service probe toggles: P8 | — |
| `gateway` | P2d; P5 | Envoy Gateway 1.10: P8 | Traefik A → **P9** (k8s). NGINX Gateway Fabric X |
| `service_mesh` | P2d; P5 | Istio ambient: P8 | Linkerd L |
| `chaos` | P2d + P2c faults; P5 | Toxiproxy: P6a | Chaos Mesh: P8. Chaos Toolkit L |
| `checkout` | P2a; P5 | Go service: P6a | Java Spring Boot 4 L |
| `worker` | P2b; P5 | Go service: P6c | — |
| `payment` | P2a + P2b; P5 | fakepay: P6a + P6b (async) | — |
| `reservation_expiry` | P2b; P5 | Failcraft service: P6c | — |
| `outbox_relay` | P2b (polling + CDC); P5 | polling relay: P6c | Debezium Server 3.7 A → **P9** |
| `reconciler` | P2b; P5 | Failcraft service: P6c | — |
| `order_saga` | P2b; P5 | **Temporal dev server → P9** | — |
| `postgres` | P2a + P2b (replicas, lag) + P2c (failover fault); P5 | PostgreSQL 18: P6a | Patroni (Docker HA) A → **P9**. CloudNativePG (k8s HA): P8 |
| `mysql` | P2b; P5 | **MySQL 9.7 LTS → P9** | MariaDB L |
| `distributed_sql` | P2b (`yugabytedb`, `tidb`) + **P9** (`vitess`, `cockroachdb`, `aurora`, `aurora_dsql`, `spanner`); P5 + **P9** flow | **YugabyteDB → P9** | TiDB A → **P9**, Vitess A (opt-in, amd64) → **P9**, CockroachDB A (opt-in, source-available) → **P9**. Aurora, Aurora DSQL, Spanner M → **P9** (model) |
| `connection_pooler` | P2b (PgBouncer) + **P9** (`proxysql`, `rds_proxy` pinning); P5 + **P9** flow | PgBouncer 1.26: P6c | ProxySQL 3.0 A → **P9**. RDS Proxy M → **P9** (model). PgDog L |
| `cache_kv` | P2b (Valkey, Lua, locks) + **P9** (`memcached` `decr` clamp); P5 + **P9** flow | Valkey 9.1: P6c | Redis 8 A → **P9**, Memcached A → **P9**. Dragonfly L, Garnet L |
| `nosql` | P2b (`dynamodb`) + **P9** (`cassandra_lwt`, `aerospike_ap`); P5 + **P9** flow | — (M) | DynamoDB Local A (opt-in, API semantics only) → **P9** |
| `queue_stream` | P2b (`kafka`, `rabbitmq`) + **P9** (`nats`, `redis_streams`, `sqs`; `redpanda` = Kafka semantics); P5 + **P9** flow | RabbitMQ 4.4: P6c (assumed, A7) | Kafka 4.4 → **P9** (Docker; Strimzi on k8s: P8), NATS JetStream 2.15 A → **P9**, Redis Streams A → **P9**, ElasticMQ A → **P9**, Redpanda A (opt-in) → **P9**. RocketMQ L, Pulsar L |
| Locks (strategy, not a box) | P2b | via Valkey/Postgres: P6c | — |
| Observability | — | otel-lgtm: P6a | OpenObserve / Jaeger v2 L |

**What P9 adds, in short:**

- **Real mode** for MySQL, ProxySQL, Patroni, YugabyteDB, TiDB, Vitess, CockroachDB, Memcached, Redis 8, DynamoDB Local, Kafka, Redpanda, NATS, Redis Streams, ElasticMQ, Debezium, Temporal, Varnish, nginx `proxy_cache`, ModSecurity + CRS, the three rate-limiter stacks, the four LB alternatives, and the Traefik gateway.
- **Models** for the LB algorithms and the eleven model variants listed above.
- **The manifest gate** that keeps it all honest.

## Assumed contracts (unlanded phases; the reconciler checks each row before execution)

A task whose assumption does not hold stops at its Step 0 and reports. It never re-implements another phase's contract.

| # | Assumption | Used by |
| --- | --- | --- |
| A1 | **P2b schema.** <ul><li>`BoxConfig` gains `Mysql(MysqlConfig)`, `DistributedSql(DistributedSqlConfig)` (field `tech: DistributedSqlTech { Yugabytedb, Tidb }`), `ConnectionPooler(PoolerConfig)`, `CacheKv(CacheKvConfig)`, `Nosql(NosqlConfig)` (`tech: NosqlTech { Dynamodb }`), `QueueStream(QueueStreamConfig)` (`tech: QueueTech { Kafka, Rabbitmq }`, **required**), `Worker`, `OutboxRelay` (`mode: polling \| cdc`), `Reconciler`, `ReservationExpiry`, `OrderSaga`.</li><li>`Role` gains `order_store`, `cache`, `queue_producer`, `queue_consumer`, `lock_backend`, `pooler`, `saga`.</li><li>`StockStrategy` gains P2b's variants, KV ones included.</li><li>`PostgresConfig` gains replicas plus `replication: async \| sync`.</li><li>`errors_total` codes gain `deadlock` and `lock_wait_timeout`.</li><li>`CAPABILITIES` has one row per store kind.</li></ul> | 2–6, 9–17 |
| A2 | **P2b model seams.** <ul><li>Postgres and MySQL statement semantics are callable per store box.</li><li>The distributed SQL model has a per-row Raft-leader service stage and 40001 conflicts.</li><li>The pooler model maps client connections onto backend connections.</li><li>The queue model has delivery, ack, redelivery and consumer-crash events, plus `queue_depth{box}` and `consumer_lag{box}`.</li><li>The KV model keeps stock in the KV store and orders in an `order_store`.</li></ul> | 3–6 |
| A3 | **P2c.** <ul><li>Kinds `cdn` (toggles `request_collapsing`, `swr: off \| naive \| async`, `ttl_ms`), `bot_filter` (`threshold`), `rate_limiter` (`algorithm: token_bucket \| leaky_bucket \| fixed_window \| sliding_window`, `scope: per_instance \| global`, `backend_failure: fail_open \| fail_closed`, `limit_per_s`, `burst`), `waiting_room`, `lottery`, `bots`, `dns`.</li><li>`Scenario.faults: Vec<Fault>` with `{at_ms, role, kind: failover \| kill \| pause \| latency \| partition \| outage, duration_ms?, …}`, aimed at roles.</li><li>Product-page `GET` traffic exists when a design has a CDN.</li><li>`requests_total` outcomes gain `hit`, `miss`, `blocked`, `challenged` and `rate_limited`, plus `origin_requests_total{box}`.</li></ul> | 2, 18, 19 |
| A4 | **P2d.** Kinds `cluster`, `deployment`, `autoscaler`, `health_probes`, `gateway` (`retries`), `service_mesh`, `chaos`. | 2, 20 |
| A5 | **P5 flow engine.** <ul><li>Every kind has a flow model, chosen by kind, in the sim crate's flow module.</li><li>Cross-validation cases live in `testdata/crossval/flashsale.json` (`{name, preset, patch, scenario, metrics: {"<metric id>": <rel tol>}}`) and run with `cargo test --release -p failcraft-sim-flashsale --test crossval`.</li></ul> If P5 chose another shape, the flow steps of Tasks 3–6 follow P5's shape. | 3–7 |
| A6 | **P6b.** <ul><li>The own-instance guard is `owninstance.CheckDSN(raw string) (*url.URL, error)` (localhost or private only; message `"<flag>: only localhost or private addresses are allowed"`), with confirmation and `--purge` hooks.</li><li>The fault runner executes `Scenario.faults` through `faults.Runner`, which maps a role to services.</li><li>fakepay has an outage window.</li></ul> | 9, 12, 13, 16, 17 |
| A7 | **P6c.** <ul><li>`services/internal/checkout.StockStore` interface (`Reserve`, `Confirm`, `Cancel`) with `PGStore` and `ValkeyStore`.</li><li>`services/internal/queue.{Producer,Consumer}` with a RabbitMQ implementation (**RabbitMQ is P6c's broker; Kafka is not**).</li><li>Binaries `worker`, `outbox`, `expiry`, `reconciler`, `waitingroom`, `lottery`.</li><li>CrowdSec bot filter; generator bot profiles and product-page GETs.</li><li>`cli/internal/flashsale.StoreClient` (`Reset`, `Gauges`, `Snapshot`, `Close`) with PG and Valkey clients.</li><li>`cli/internal/run.Poller` (`Poll(ctx) (map[string]float64, error)`).</li><li>Images `valkey`, `rabbitmq`, `pgbouncer`, `crowdsec`, `openresty`.</li><li>Renderers for its kinds.</li></ul> If P6c landed Kafka instead of RabbitMQ, Task 14 implements RabbitMQ with the same tests. | 8–19 |
| A8 | **P6a Tasks 15–17 landed:** `cli/e2e` helpers `up`, `runReal`, `down`, `check`, `sumCounter`, `goodput`, `loadConformance`, plus `FAILCRAFT_MEASURE` and `make e2e-real`. | 9–21 |
| A9 | **P8.** <ul><li>`k8s.Render(project string, svcs []stack.Service, o k8s.Options) ([]byte, error)`.</li><li>`k8s.Addon{Name, Chart, Version, Values}` installed with Helm as a Go library.</li><li>`make k8s-it` with an isolated kind cluster and `KUBECONFIG=$(CURDIR)/tmp/kind/kubeconfig`.</li><li>CloudNativePG for Postgres with replicas, Strimzi for Kafka, and Envoy Gateway on k8s.</li><li>`k8s.Supported() []flashsale.KindTech`.</li></ul> | 20, 21 |
| A10 | **`up` validates every design through the WASI `validate` command** (P6a Task 12), so Task 2's validation also gates real mode. | 8–19 |

## Planner decisions

- **D1. `tech` fields.**
  - One enum per kind, with `#[serde(default)]` and `skip_serializing_if = "is_default"`. The variant marked `#[default]` is the spec default.
  - An existing tech enum from P2b/P2c/P2d (A1) gets P9's variants appended, never renamed.
  - Real-only alternatives with identical modelled behaviour (Varnish ↔ nginx cache, CrowdSec ↔ ModSecurity, Valkey ↔ Redis 8, Envoy Gateway ↔ Traefik, Kafka ↔ Redpanda) are capability rows only: the model ignores them, so no hash depends on them.
  - Patroni is not a `tech`. A `postgres` box with replicas renders as Patroni on Docker (CloudNativePG on k8s, P8).
  - Debezium is not a `tech` either. `outbox_relay.mode = cdc` renders as Debezium Server.
- **D2. Capability matrix.**
  - `TECH_CAPABILITIES` in `validate.rs`, mirrored in `capabilities.ts`, holds per (kind, tech) the supported strategies, isolations, LB algorithms, pooled store families and `max_conn` support.
  - The builder fills it from vendor docs (§7.7). Each task's Step 1 checks its rows against the docs and records the URLs in the report, and the docs win over this plan.
  - The values below are the starting point.

  | Kind / tech | Allowed |
  | --- | --- |
  | LB `nginx` | round_robin, least_conn, p2c, ring_hash |
  | LB `haproxy` | round_robin, least_conn, p2c, ring_hash; `max_conn_per_backend` |
  | LB `envoy` | round_robin, p2c, ring_hash |
  | LB `traefik` | round_robin, p2c |
  | LB `apisix` | round_robin, least_conn, ring_hash, ewma |
  | `peak_ewma` | no real tech (model only) |
  | dsql `vitess` | MySQL semantics: read_committed, repeatable_read; naive_rmw, select_for_update, optimistic, conditional_update |
  | dsql `cockroachdb` | serializable only; same four strategies |
  | dsql `aurora` | Postgres semantics; all Postgres isolations and strategies |
  | dsql `aurora_dsql` | repeatable_read only; optimistic, conditional_update, select_for_update (no lock: OCC) |
  | dsql `spanner` | serializable only; the four strategies |
  | pooler `pgbouncer` | Postgres family (postgres, yugabytedb, cockroachdb, aurora) |
  | pooler `proxysql` | MySQL family (mysql, tidb, vitess) |
  | pooler `rds_proxy` | both families (model only) |
  | cache `memcached` | strategy `memcached_decr` only; also valid as `cache` role |
  | cache `redis` | same as valkey |
  | nosql `cassandra_lwt`, `aerospike_ap` | conditional_update only |
  | rate limiter `nginx_envoy` | leaky_bucket per_instance (nginx), fixed_window global (Envoy) |
  | rate limiter `apisix` | leaky_bucket, fixed_window, sliding_window; per_instance or global |
  | rate limiter `haproxy` | sliding_window per_instance |

- **D3. New model behaviours (exact engine).**
  - **LB `ewma` / `peak_ewma`.**
    - Each replica keeps `ewma_ns`, updated on every response: `ewma += (sample − ewma) · (1 − libm::exp(−Δt/τ))`, with τ = `EWMA_DECAY_NS` = 10 s (planner choice; constant, not a setting).
    - `peak_ewma` jumps to the sample when the sample is greater.
    - Pick: two draws from `box/{id}/lb`, then the lower `ewma_ns · (inflight + 1)`; a tie goes to the lower index.
  - **LB `ring_hash`.**
    - 100 virtual nodes per replica at `splitmix64(replica << 32 | vnode)`, kept in a sorted `Vec<(u64, u32)>`.
    - Key = `splitmix64(buyer)`; the first point ≥ key, wrapping around.
    - The same buyer always reaches the same replica.
  - **LB `max_conn_per_backend: Option<u32>`.** The LB never sends to a replica whose in-flight count equals the cap. Requests wait in a FIFO at the LB (`queue_depth{box=<lb>}`). Without the cap, behaviour is unchanged.
  - **Vitess hot-row protection.**
    - Per row: at most `VITESS_HOT_ROW_CONCURRENT` = 5 transactions hold or await the row lock, and up to `VITESS_HOT_ROW_QUEUE` = 20 more wait at the tablet.
    - Across rows, at most `VITESS_HOT_ROW_TOTAL` = 1,000 wait in total.
    - Beyond that: immediate retryable error `hot_row_protection`. Source: research, tech-data.
  - **CockroachDB:** Postgres SERIALIZABLE semantics; isolation restricted to serializable. No new state machine.
  - **Aurora.**
    - Postgres semantics.
    - Reader lag `Uniform(0, 100 ms)`.
    - A `failover` fault on the box makes it unavailable for `Uniform(30 s, 60 s)`, drawn from `box/{id}/failover`.
    - Source: research ("replica lag <100ms, failover 30–60s").
  - **Aurora DSQL.**
    - No row locks and no lock waits.
    - Reads come from the snapshot taken at the first statement.
    - At commit, if any row in the write set or the `FOR UPDATE` read set has a commit newer than the snapshot, the transaction aborts with `40001`.
    - The result is retry amplification on hot rows.
  - **Spanner:** serializable; each read-write commit holds its locks for one extra `commit_wait` sample. `commit_wait: Option<Dist>` is required for `spanner` and rejected elsewhere. It has no default, because the research gives no number; tests use constant 5 ms.
  - **Cassandra LWT.**
    - One CAS takes `paxos_rounds` = 2 (`paxos: v2`, the default) or 4 (`v1`) round trips of the box's write time.
    - A CAS that starts while another CAS on the same key is in flight restarts its prepare (`retries_total{box}`).
    - A CAS whose commit lands after `cas_timeout_ms` has still applied, but the caller gets `timeout` and `errors_total{code="cas_timeout"}`.
    - `cas_timeout_ms` is required for `cassandra_lwt`.
  - **Aerospike AP.**
    - It behaves like an atomic conditional write.
    - During a `partition` fault on its role, each side accepts writes against its own copy, with the client side chosen by `box/{id}/partition`.
    - On heal, last-write-wins by generation, so lost updates appear (oversold).
  - **Memcached `decr`:** `StockStrategy::MemcachedDecr { on_zero: success | sold_out }`.
    - `decr` clamps at 0.
    - `success` treats a returned 0 as a sale, which oversells.
    - `sold_out` turns away the buyer who took the last unit, which undersells (the unit is never restored).
  - **Pooler pinning.**
    - `pinned_share: f64` in [0, 1], default 0; allowed only for `proxysql` and `rds_proxy`.
    - At init, each client connection draws once from `box/{id}/pin`.
    - A pinned client keeps its first backend connection for the whole run, so multiplexing is lost.
    - The `backend_connections{box}` and `pinned_connections{box}` gauges show it.
  - **Broker delivery semantics:** `delivery: Option<Delivery>`, tagged `kind`, which must equal the tech.
    - `nats { ack_wait_ms = 30000, max_deliver: Option<u32> = None, max_ack_pending = 1000 }`: redelivery after AckWait; delivery stalls while unacked ≥ `max_ack_pending`; after `max_deliver` the message is dropped (`messages_dropped_total{box,reason="max_deliver"}`; no DLQ).
    - `redis_streams { xautoclaim_ms: Option<u32> = None, maxlen: Option<u32> = None }`: a crashed consumer's entries stay unacked until an XAUTOCLAIM pass, and never if none is set; MAXLEN trims unconsumed entries (`reason="maxlen"`).
    - `sqs { visibility_timeout_ms = 30000, max_receive_count: Option<u32> = None, fifo = false }`: redelivery after visibility; redrive to a DLQ (`messages_dlq_total{box}`); FIFO caps at 300 msg/s (research marks this third-party ⚠, and the parameter source says so).
    - `redpanda` uses Kafka semantics with no `delivery`.
    - Defaults are from research.
- **D4. Flow approximations** (P5 shape, A5):
  - LB `ewma`, `peak_ewma`, `ring_hash`: split ∝ 1/latency, ∝ 1/latency, and even.
  - `max_conn`: an M/M/c queue at the LB with c = the cap per replica.
  - Vitess: M/M/5/25 blocking per hot row gives the `hot_row_protection` rate.
  - Aurora DSQL and Cassandra contention: per-attempt conflict probability `p = 1 − libm::exp(−λ_row · W)` (W = mean transaction duration), expected retries `p/(1−p)` capped at `max_retries`.
  - Spanner: lock hold += E[commit_wait].
  - Aerospike: lost updates = minority-side write rate × partition duration.
  - Memcached: oversold = arrivals after stock exhaustion (`success`), undersold = 1 per SKU (`sold_out`).
  - Pinning: backend connections = `pinned_share · clients + (1 − pinned_share) · multiplexed`.
  - Brokers: redelivery rate = crash rate × unacked; a stall when `λ · ack_time > max_ack_pending`.
  - Tolerances are the builder's (§16). Each crossval case states them.
- **D5. New shared metric IDs** (model and real; labels sorted by key):
  - `backend_inflight{backend,box}` (LB → replica, gauge);
  - `backend_connections{box}` and `pinned_connections{box}` (pooler, gauges);
  - `unacked{box}` (gauge);
  - `redeliveries_total{box}`;
  - `messages_dropped_total{box,reason}`;
  - `messages_dlq_total{box}`;
  - `wal_retained_bytes{box}` (Debezium slot; real only, and the model's P2b CDC gauge if it has one);
  - `task_queue_backlog{box}` (saga, gauge).
  - New `errors_total` codes: `hot_row_protection`, `cas_timeout`.
- **D6. Images** (tags are the latest stable at execution; `pin-images` records the digest and per-platform sizes; `arm64` = a `linux/arm64` size exists):

  | Name | Image | Licence | Opt-in | RAM estimate MiB (replaced in Task 21) |
  | --- | --- | --- | --- | --- |
  | `mysql` | `docker.io/library/mysql:9.7` | GPL-2.0 | — | 512 (research ≈ 0.5 GB) |
  | `proxysql` | `docker.io/proxysql/proxysql:3.0` | GPL-3.0 | — | 128 |
  | `tidb`, `tikv`, `pd` | `docker.io/pingcap/{tidb,tikv,pd}` (one version) | Apache-2.0 | — | 512 + 1536 + 256 (research 2–4 GB) |
  | `vitess` | `docker.io/vitess/vttestserver` (mysql80) | Apache-2.0 | `vitess` (spec: opt-in; amd64 only; > 4 GB) | 4608 |
  | `yugabytedb` | `docker.io/yugabytedb/yugabyte` | Apache-2.0 | — | 2048 |
  | `cockroachdb` | `docker.io/cockroachdb/cockroach` | CockroachDB Software License (source-available) | `cockroachdb` | 1024 |
  | `patroni` | built locally: `failcraft-patroni:dev`, FROM the pinned `postgres` digest + Patroni (MIT) | PostgreSQL + MIT | — | 384 per node |
  | `etcd` | `quay.io/coreos/etcd:v3.6` | Apache-2.0 | — | 64 |
  | `haproxy` | `docker.io/library/haproxy:3.4` | GPL-2.0 | — | 64 |
  | `redis` | `docker.io/library/redis:8` (≥ 8.0: AGPLv3 option, research) | AGPL-3.0 | — | 128 |
  | `memcached` | `docker.io/library/memcached:1.6` | BSD-3-Clause | — | 64 |
  | `dynamodb-local` | `docker.io/amazon/dynamodb-local` | Amazon DynamoDB Local licence (not OSI) | `dynamodb-local` | 512 |
  | `kafka` | `docker.io/apache/kafka:4.4` | Apache-2.0 | — | 1024 (research ≈ 1 GB) |
  | `redpanda` | `docker.redpanda.com/redpandadata/redpanda` | BSL (source-available) | `redpanda` | 512 |
  | `nats` | `docker.io/library/nats:2.15` | Apache-2.0 | — | 64 |
  | `elasticmq` | `docker.io/softwaremill/elasticmq-native` | Apache-2.0 | — | 64 |
  | `debezium-server` | `quay.io/debezium/server:3.7` | Apache-2.0 | — | 768 (research 0.3–1 GB) |
  | `temporal` | the Temporal CLI image running `server start-dev` (MIT); confirm image name and entrypoint in Task 17 Step 1 | MIT | — | 512 |
  | `varnish` | `docker.io/library/varnish:9.1` | BSD-2-Clause | — | 320 (256 MB storage) |
  | `modsecurity-crs` | `docker.io/owasp/modsecurity-crs:4.25-nginx` | Apache-2.0 | — | 192 |
  | `envoy` | `docker.io/envoyproxy/envoy:v1.40` | Apache-2.0 | — | 96 |
  | `ratelimit` | `docker.io/envoyproxy/ratelimit` | Apache-2.0 | — | 64 |
  | `apisix` | `docker.io/apache/apisix:3.21` (standalone YAML, no etcd) | Apache-2.0 | — | 192 |
  | `traefik` | `docker.io/library/traefik:v3.8` | MIT | — | 96 |

  "RAM estimate" means planner estimates where the research gives none. They are labelled as such in code comments and measured in Task 21 (§16: "measure, don't guess").
- **D7. Opt-in and emulation.**
  - `images.json` gains `"opt_in": "<reason>"` (for example `"source-available: CockroachDB Software License"`).
  - `up --opt-in <name>[,<name>]` consents per image name.
  - `up --emulate-amd64` lets images without arm64 run on arm64 hosts with `platform: linux/amd64` and a Warn line `"<name> runs under x86 emulation: slow, and timings will not match native"`.
- **D8. Store wire dialects.**
  - Checkout gets `MySQLStore` (Task 9), which TiDB, Vitess and ProxySQL reuse.
  - YugabyteDB, CockroachDB and Patroni reuse `PGStore`.
  - MySQL timestamps use `SYSDATE(6)` (execution time; `NOW()` would return statement start).
  - MySQL codes: 1213 → `deadlock`, 1205 → `lock_wait_timeout`, 1062 → `unique_violation`, 1040 → `too_many_clients`, context deadline → `timeout`.
  - The Toxiproxy upstream port follows the store's (kind, tech) via `storePort`: postgres 5432, patroni (HAProxy primary) 5000, mysql 3306, tidb 4000, yugabytedb 5433, cockroachdb 26257, vitess (as the image documents, Task 10 Step 1).
- **D9. Real-mode key effects.** These are the qualitative definition of done, extending the §8.9 table. Each named swap (§7.7) of preset 4 must "never oversell". Beyond that:

  | Alternative | Must reproduce |
  | --- | --- |
  | MySQL | preset 1 oversells **with no** `40001` (Postgres at REPEATABLE READ errors instead) |
  | CockroachDB | preset 1 does not oversell, and `40001` > 0 |
  | ProxySQL | `pinned_share` 1.0 lifts `backend_connections` to the checkout pool total; 0 keeps it at ProxySQL's backend limit |
  | Patroni | async failover loses acknowledged commits (an orphan capture); sync failover does not |
  | Memcached | `on_zero: success` oversells; `sold_out` undersells |
  | Redis 8 | preset 8's key effect, as with Valkey |
  | Kafka / NATS / Redis Streams / ElasticMQ | preset 8's checks with each queue swap, plus: Kafka hot partition; NATS MaxAckPending stall; Redis Streams PEL growth; SQS visibility redelivery |
  | Debezium | the connector down makes WAL retention grow; a restart delivers duplicates and `duplicate_orders` still passes |
  | Temporal | a payment outage makes saga retries and backlog grow, and orders settle afterwards |
  | Varnish / nginx cache | collapsing shields the origin; with it off, the origin is stampeded at TTL expiry |
  | ModSecurity + CRS | bots are blocked; a strict threshold blocks some humans |
  | Rate limiters | fixed window lets ≈ 2× through at the boundary; per-instance limits multiply with replicas; fail-open vs fail-closed |
  | HAProxy | `max_conn` keeps per-backend in-flight ≤ the cap and queues at the LB |
  | Traefik gateway (k8s) | preset 4 through the Gateway never oversells |

- **D10. Heavy e2e tests** (Vitess, TiDB, YugabyteDB, CockroachDB, Patroni, Redpanda, Temporal) run only with `FAILCRAFT_E2E_HEAVY=1`. On arm64 hosts, Vitess also needs `FAILCRAFT_EMULATE=1`. Otherwise the test calls `t.Skip` with that reason. The nightly job sets both on amd64 Linux.

## File Structure

| Path | Responsibility | Task |
| --- | --- | --- |
| `testdata/flashsale/catalogue.json` | manifest: every (kind, tech), status, phases, opt-in, arm64, strategies | 1 |
| `apps/web/test/catalogue-manifest.test.ts` | MDX frontmatter ↔ manifest | 1 |
| `schema/src/flashsale/design.rs` | `tech` enums, new algorithm/strategy variants, new optional fields | 2 |
| `sims/flashsale/model/src/validate.rs` | `TECH_CAPABILITIES`, new rules and messages | 2 |
| `sims/flashsale/model/tests/catalogue.rs` | manifest ↔ schema/capabilities parity | 2 |
| `sims/flashsale/ui/src/capabilities.ts`, `test/validation-vectors.json`, `test/roles.test.ts` | TS mirror and shared vectors | 2 |
| `sims/flashsale/model/src/lb.rs` (create) + model wiring | LB algorithms, LB queue | 3 |
| `sims/flashsale/model/src/dsql.rs` (create) | Vitess gate, DSQL OCC, Spanner commit wait, Aurora lag/failover | 4 |
| `sims/flashsale/model/src/nosql.rs`, `pinning.rs` (create) | Cassandra, Aerospike, Memcached decr, pooler pinning | 5 |
| `sims/flashsale/model/src/delivery.rs` (create) | NATS, Redis Streams, SQS semantics | 6 |
| `sims/flashsale/model/tests/{lb,dsql,nosql,delivery}.rs` | behaviour tests | 3–6 |
| flow module files (P5 shape) + `testdata/crossval/flashsale.json` | flow models, cross-validation cases | 3–6 |
| `testdata/goldens/flashsale-catalogue.json`, `testdata/conformance/flashsale-catalogue.json` | new goldens, model + real conformance vectors | 7 |
| `cli/internal/flashsale/registry.go` (create), `design.go` | `KindTech`, `techOf`, `register`, `RealSupport`, `Unsupported` | 8 |
| `cli/internal/images/{images.go,images.json}`, `cli/internal/preflight/preflight.go`, `cli/internal/stack/{service.go,compose.go}`, `cli/cmd/failcraft/up.go` | opt-in, arm64/emulation, distributed SQL rule, `platform` | 8 |
| `cli/internal/flashsale/render_<tech>.go` (+ `_test.go`) | one renderer per technology | 9–19 |
| `cli/internal/flashsale/migrations/mysql/001_init.sql`, `mysql.go` | MySQL schema, `MySQLClient` | 9 |
| `services/internal/checkout/{mysql_store,memcached_store,dynamo_store}.go` | store dialects | 9, 13 |
| `services/internal/queue/{kafka,nats,redisstreams,sqs}.go` | broker adapters | 14, 15 |
| `services/cmd/saga/main.go`, `services/internal/saga/` | Temporal worker and workflow | 17 |
| `cli/internal/flashsale/patroni/Dockerfile` | Patroni image | 12 |
| `cli/internal/run/poll_<tech>.go` | third-party gauges → shared IDs | 10, 14–17 |
| `cli/internal/k8s/*_p9_test.go` and P8's add-on table | k8s renders, Traefik add-on | 20 |
| `cli/e2e/catalogue_{data,kv,messaging,services,edge,lb}_test.go`, `catalogue_helpers_test.go` | key-effect tests (D9) | 9–19, 21 |

---

### Task 1: Catalogue manifest and box-page consistency

**Starts now.** It depends only on the spec and the landed box pages.

**Files:**
- Create: `testdata/flashsale/catalogue.json`, `apps/web/test/catalogue-manifest.test.ts`

**Interfaces:**
- Consumes: `readContent("boxes")` from `apps/web/lib/content/read.ts`.
- Produces: manifest format version 1, read by Tasks 2, 8 and 21:

```json
{"version":1,"entries":[
 {"kind":"load_balancer","tech":"haproxy","status":"alternative","labels":["HAProxy 3.4 LTS"],
  "model":"P2a","real":{"docker":"P9","k8s":"P9","own":null},"opt_in":null,"arm64":true,"strategies":null}
]}
```

  - `tech` is `""` for a kind without a selector.
  - `status` is one of `default | alternative | model_only | later | out_of_scope`.
  - `labels` are the exact `real_default`/`real_alternatives` strings from the box page that this entry covers.
  - `real.*` holds a phase string or `null` (`null` everywhere for `model_only`).
  - `strategies` holds the strategy tags for a stock-store tech, otherwise `null`.
  - Entries are sorted by `(kind, tech)`.
  - The model-only variants with no box-page label (aurora, aurora_dsql, spanner, rds_proxy, cassandra_lwt, aerospike_ap, peak_ewma as `load_balancer`/`peak_ewma`) have `labels: []`.

- [ ] **Step 1: Write the failing test** `apps/web/test/catalogue-manifest.test.ts`:

```ts
test("every box-page technology is in the manifest", () => {
  // for each box entry: real_default and each real_alternatives string appears in exactly one manifest entry's labels for that kind
});
test("every manifest kind has a box page and every status is legal", () => {
  // kinds ⊆ box kinds (30); status ∈ the five; out_of_scope/later entries have real.docker === null
});
test("every spec §7.3 non-later alternative is P9-or-earlier", () => {
  // entries with status default|alternative: real.docker !== null || real.k8s !== null; model !== null
  expect(manifest.entries.filter((e) => e.status === "alternative" && e.real.docker === null && e.real.k8s === null)).toEqual([]);
});
test("opt-in entries are exactly the source-available or spec-opt-in ones", () => {
  expect(optInTechs).toEqual(["cockroachdb", "dynamodb", "redpanda", "vitess"]); // sorted tech names whose opt_in != null
});
```

- [ ] **Step 2: Run it.** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/catalogue-manifest.test.ts`. Expected: FAIL (`ENOENT … catalogue.json`).
- [ ] **Step 3: Write `catalogue.json`** from the Coverage matrix above: one entry per row and per alternative, with each status and owner as given. Box-page strings that the spec does not list get `out_of_scope`: "Coraza via HAProxy", "Anubis (proof of work)", "App-level Redis limiter", "NGINX Gateway Fabric 2.9", "VPA (model only)". Strings marked later get `later`. Then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/flashsale/catalogue.json apps/web/test/catalogue-manifest.test.ts`.
- [ ] **Step 4: Run Step 2's command.** Expected: PASS, 4 tests.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Tech selectors, capability matrix, validation vectors

**Step 0:** confirm A1–A4 against the landed `schema/src/flashsale/design.rs` and `validate.rs`. Record the actual P2b/P2c/P2d enum names in the report and use them.

**Files:**
- Modify: `schema/src/flashsale/design.rs`, `sims/flashsale/model/src/validate.rs`, `sims/flashsale/ui/src/capabilities.ts`, `sims/flashsale/ui/test/validation-vectors.json`, `sims/flashsale/ui/test/roles.test.ts`; generated: `schema/generated/*.schema.json`, `packages/schema-ts/src/generated.ts` (`make schema`)
- Create: `sims/flashsale/model/tests/catalogue.rs`

**Interfaces:**
- Produces (Rust; serde names in snake_case):
  - `LbTech { #[default] Nginx, Haproxy, Envoy, Traefik, Apisix }`.
  - `LbAlgorithm` += `Ewma, PeakEwma, RingHash`.
  - `BoxConfig::LoadBalancer { algorithm, #[serde(default, skip_serializing_if="is_default")] tech: LbTech, #[serde(default, skip_serializing_if="Option::is_none")] max_conn_per_backend: Option<u32> }`.
  - `DistributedSqlTech` += `Vitess, Cockroachdb, Aurora, AuroraDsql, Spanner`; `DistributedSqlConfig` += `commit_wait: Option<Dist>`.
  - `PoolerTech { #[default] Pgbouncer, Proxysql, RdsProxy }`; `PoolerConfig` += `tech`, `pinned_share: f64` (default 0, skipped at 0).
  - `CacheTech { #[default] Valkey, Redis, Memcached }`; `StockStrategy::MemcachedDecr { on_zero: OnZero }` with `OnZero { Success, SoldOut }`.
  - `NosqlTech` += `CassandraLwt, AerospikeAp`; `NosqlConfig` += `paxos: Option<Paxos { V1, V2 }>`, `cas_timeout_ms: Option<u32>`.
  - `QueueTech` += `Nats, RedisStreams, Sqs, Redpanda`; `QueueStreamConfig` += `delivery: Option<Delivery>`, where `Delivery` is tagged `kind`: `Nats { ack_wait_ms: u32, max_deliver: Option<u32>, max_ack_pending: u32 } | RedisStreams { xautoclaim_ms: Option<u32>, maxlen: Option<u32> } | Sqs { visibility_timeout_ms: u32, max_receive_count: Option<u32>, fifo: bool }`.
  - `CdnTech { #[default] Varnish, NginxProxyCache }`, `BotFilterTech { #[default] Crowdsec, ModsecurityCrs }`, `RateLimiterTech { #[default] NginxEnvoy, Apisix, Haproxy }`, `GatewayTech { #[default] EnvoyGateway, Traefik }`, each as a `tech` field on its config.
  - `pub struct TechCapability { pub kind: &'static str, pub tech: &'static str, pub strategies: &'static [&'static str], pub isolations: &'static [Isolation], pub algorithms: &'static [&'static str], pub pools: &'static [&'static str], pub max_conn: bool }` and `pub const TECH_CAPABILITIES: &[TechCapability]` (D2), re-exported from the crate root.
- Validation messages (exact):
  - `"<id>: algorithm <a> not supported by load_balancer tech <t>"`
  - `"<id>: max_conn_per_backend not supported by load_balancer tech <t>"`
  - `"<id>: max_conn_per_backend must be > 0"`
  - `"<id>: strategy <x> not supported by <kind> tech <t>"`
  - `"<id>: isolation <i> not supported by <kind> tech <t>"`
  - `"<id>: <pooler tech> cannot pool <store kind> tech <t>"`
  - `"<id>: pinned_share needs tech proxysql or rds_proxy"`
  - `"<id>: pinned_share must be in [0, 1]"`
  - `"<id>: commit_wait is required for tech spanner"`
  - `"<id>: commit_wait is only valid for tech spanner"`
  - `"<id>: cassandra_lwt needs cas_timeout_ms"`
  - `"<id>: delivery <k> does not match tech <t>"`
- TS: `TECH_CAPABILITIES` (same rows), `supportedTechs(kind: BoxKind): string[]`, `supportedStrategies(kind, tech?)`, `supportedIsolations(kind, tech?)`, `supportedAlgorithms(tech: string): string[]`. The existing one-argument calls keep working.

- [ ] **Step 1: Check the D2 rows against vendor docs.** Record the URLs; a doc that disagrees wins.
- [ ] **Step 2: Write the failing tests.** `sims/flashsale/model/tests/catalogue.rs`:

```rust
#[test] fn manifest_techs_match_schema() {
    // every catalogue.json entry with model != null and tech != "" deserializes as `{"kind":k,"tech":t,...minimal}` (helper `minimal_box(kind, tech)`);
    // and every serde variant name of the tech enums appears in the manifest (list them via schemars enum values)
}
#[test] fn manifest_strategies_match_capabilities() {
    // for each manifest entry with strategies != null: TECH_CAPABILITIES row (kind, tech).strategies == entry.strategies (as sets)
}
#[test] fn default_tech_is_skipped_and_goldens_unchanged() {
    let lb: BoxSpec = serde_json::from_value(json!({"id":"lb","kind":"load_balancer","algorithm":"round_robin"})).unwrap();
    assert_eq!(serde_json::to_value(&lb).unwrap(), json!({"id":"lb","kind":"load_balancer","algorithm":"round_robin"}));
}
#[test] fn tech_capabilities_reject() {
    // one assert_eq!(err, "<exact message>") per message listed above, built from base_design() + set()
}
```

  Append to `validation-vectors.json` one `ok: false` case per message, with `message` set to the exact text, plus `ok: true` cases for `lb haproxy max_conn 4`, `lb apisix ewma` and `pooler proxysql → mysql pinned_share 0.5`. Append to `roles.test.ts`: `test("tech capabilities mirror")`, asserting `supportedAlgorithms("traefik")` equals `["round_robin","p2c"]` and `supportedStrategies("cache_kv","memcached")` equals `["memcached_decr"]`.
- [ ] **Step 3: Run them.** `cargo test --locked -p failcraft-sim-flashsale --test catalogue` and `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/roles.test.ts test/validate.test.ts`. Expected: FAIL (unknown variant `haproxy`, missing exports).
- [ ] **Step 4: Implement** the types, `TECH_CAPABILITIES`, the rules (run in the existing fixed order, after the P2a/P2b capability rules, so the first error stays stable) and the TS mirror. Then run `make schema`.
- [ ] **Step 5: Verify.** Run:
  - `cargo test --locked -p failcraft-sim-flashsale -p failcraft-schema && cargo test --locked -p failcraft-registry --test golden && make schema-check`
  - `PATH=/opt/homebrew/bin:$PATH make wasm && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run`
  - `git diff --exit-code testdata/goldens/`

  Expected: all pass, and the goldens show no diff.
- [ ] **Step 6: Build the engine asset the Go lane uses:** `make cli-wasm`. Expected: `cli/internal/assets/dist/engine.wasm` is rebuilt and the command exits 0.
- [ ] **Step 7:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Load-balancer algorithms and backend queueing (exact + flow)

**Files:**
- Create: `sims/flashsale/model/src/lb.rs`, `sims/flashsale/model/tests/lb.rs`
- Modify: `sims/flashsale/model/src/model.rs` (LB pick and queue call sites), `metrics.rs` (`backend_inflight`), the P5 flow LB file, `testdata/crossval/flashsale.json`

**Interfaces:**
- Consumes: `LbAlgorithm`, `max_conn_per_backend` (Task 2).
- Produces:
  - `pub(crate) struct LbState { ewma_ns: Vec<f64>, last_ns: Vec<u64>, ring: Vec<(u64, u32)>, queue: VecDeque<u32> }`.
  - `pub(crate) fn pick(&mut self, alg: LbAlgorithm, inflight: &[u32], buyer: u32, now: u64, rng: &mut impl Rng) -> Option<u32>`. `None` means every replica is at the cap, so the request waits in the queue.
  - `pub(crate) fn observe(&mut self, replica: u32, latency_ns: u64, now: u64, peak: bool)`.
  - `pub(crate) const EWMA_DECAY_NS: u64 = 10_000_000_000`, `VNODES: u32 = 100`.

- [ ] **Step 1: Write the failing tests** `tests/lb.rs`. Each test uses two checkout boxes behind one LB, with `common::` helpers:

```rust
#[test] fn ring_hash_is_sticky_per_buyer() { /* double_click_prob 1.0: both requests of every buyer reach the same checkout; assert from witness/domain events or per-box requests_total that no buyer split */ }
#[test] fn ewma_steers_away_from_slow_backend() { /* checkout-a app_time 2 ms, checkout-b 20 ms: requests_total{box="checkout-a"} > 3 × checkout-b */ }
#[test] fn peak_ewma_reacts_faster_than_ewma() { /* same design; peak_ewma sends fewer requests to checkout-b than ewma */ }
#[test] fn max_conn_caps_inflight_and_queues_at_lb() {
    // haproxy, max_conn_per_backend 4: max over buckets of backend_inflight{backend=*,box="lb"} <= 4.0; max queue_depth{box="lb"} > 0
}
#[test] fn no_cap_means_unchanged_behaviour() { /* p2c without max_conn: result_hash equals the P2a preset-2 golden case's hash read from testdata/goldens */ }
```

  Append crossval cases `lb-ewma` (`requests_total` per checkout ±15%) and `lb-maxconn` (`latency_ns` p50 ±25%) to `testdata/crossval/flashsale.json`.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test lb`. Expected: FAIL (the `ewma` arm `unimplemented`, or the assertions).
- [ ] **Step 3: Implement** `lb.rs` per D3, and the flow split and M/M/c queue per D4. The ring is built at init and the queue is reserved at init, so there is no allocation in `handle`.
- [ ] **Step 4: Verify.** Run `cargo test --locked --release -p failcraft-sim-flashsale --test lb --test crossval && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Distributed SQL flavours (exact + flow)

**Files:**
- Create: `sims/flashsale/model/src/dsql.rs`, `sims/flashsale/model/tests/dsql.rs`
- Modify: P2b's distributed SQL model call sites, `metrics.rs` (code `hot_row_protection`), P5 flow file, `testdata/crossval/flashsale.json`

**Interfaces:**
- Consumes: `DistributedSqlTech`, `commit_wait` (Task 2); A2 seams.
- Produces:
  - `pub(crate) struct HotRowGate { per_row: Vec<(u8, u8)>, total_queued: u32 }`, with `fn admit(&mut self, row: u32) -> Admit { Run, Queue, Reject }` and `fn release(&mut self, row: u32) -> Option<u32>` (the next queued attempt);
  - `pub(crate) fn occ_conflict(snapshot_seq: u64, touched: &[u32], last_commit_seq: &[u64]) -> bool`;
  - constants `VITESS_HOT_ROW_CONCURRENT = 5`, `VITESS_HOT_ROW_QUEUE = 20`, `VITESS_HOT_ROW_TOTAL = 1000`;
  - Aurora: `AURORA_LAG_MAX_NS = 100_000_000`, `AURORA_FAILOVER_NS = (30_000_000_000, 60_000_000_000)`.

- [ ] **Step 1: Write the failing tests** `tests/dsql.rs`. Default scenario, preset-4-shaped design with the store box replaced:

```rust
#[test] fn vitess_hot_row_protection_rejects_beyond_25() { /* select_for_update, 2000 buyers spike: errors_total{box="checkout",code="hot_row_protection"} > 0; oversold pass */ }
#[test] fn vitess_gate_never_exceeds_limits() { /* unit: HotRowGate admits 5 Run, 20 Queue, 26th Reject; release hands the oldest queued */ }
#[test] fn cockroachdb_rejects_read_committed() { /* error "<id>: isolation read_committed not supported by distributed_sql tech cockroachdb" */ }
#[test] fn aurora_dsql_amplifies_retries_on_hot_row() { /* conditional_update: retries_total(dsql) > 2 × retries_total(yugabytedb same design); oversold pass */ }
#[test] fn aurora_dsql_never_waits_for_locks() { /* lock_waits_total{box=<store>} absent or 0 */ }
#[test] fn spanner_commit_wait_caps_hot_row_throughput() {
    // select_for_update, commit_wait constant 5 ms: confirmed-per-second interior rate within ±10% of 1e9 / (E[hold] + 5e6) (analytic, as P2a tests/analytic.rs)
}
#[test] fn aurora_failover_unavailable_30_to_60s() { /* P2c failover fault at 5 s on the stock_store role: first successful commit after it lands in [35 s, 65 s] */ }
```

  Append crossval cases `dsql-vitess-hot-row` (error rate ±20%), `dsql-occ` (`retries_total` ±25%) and `dsql-spanner` (throughput ±10%).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test dsql`. Expected: FAIL.
- [ ] **Step 3: Implement** per D3/D4.
  - Vitess runs P2b's MySQL statement semantics behind `HotRowGate`.
  - CockroachDB and Aurora reuse Postgres semantics; Aurora adds its lag and failover draws.
  - DSQL replaces lock acquisition with `occ_conflict` at commit.
  - Spanner holds locks for a `commit_wait` draw from `box/{id}/commit_wait` before release.
- [ ] **Step 4: Verify.** Run Task 3's Step 4 command with `--test dsql`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: NoSQL flavours, Memcached `decr`, pooler pinning (exact + flow)

**Files:**
- Create: `sims/flashsale/model/src/{nosql.rs,pinning.rs}`, `sims/flashsale/model/tests/nosql.rs`
- Modify: P2b NoSQL, KV and pooler call sites, `metrics.rs` (`cas_timeout`, `backend_connections`, `pinned_connections`), P5 flow files, `testdata/crossval/flashsale.json`

**Interfaces:**
- Consumes: Task 2 fields; A2, A3 (partition fault).
- Produces:
  - `pub(crate) fn paxos_rounds(p: Paxos) -> u32` (V1 → 4, V2 → 2);
  - `pub(crate) struct ApCopies { sides: [Vec<(u64 /*value*/, u64 /*generation*/)>; 2], partitioned: bool }`, with `fn heal(&mut self) -> Vec<LostWrite>`;
  - `pub(crate) fn memcached_decr(value: u64, qty: u64) -> u64` (saturating);
  - `pub(crate) struct Pinning { pinned: Vec<bool>, pinned_backend: Vec<Option<u32>> }`.

- [ ] **Step 1: Write the failing tests** `tests/nosql.rs`:

```rust
#[test] fn cassandra_lwt_contention_times_out_with_applied_writes() {
    // cas_timeout_ms 50, hot key, 2000 buyers: errors_total{code="cas_timeout"} > 0; with checkout idempotency off and client retries,
    // duplicate_orders or oversold fails (unknown outcome retried) — assert at least one of the two is Fail
}
#[test] fn cassandra_v1_slower_than_v2() { /* p50 latency(v1) > 1.8 × p50(v2) at low load */ }
#[test] fn aerospike_ap_loses_updates_only_under_partition() {
    // no faults → oversold pass; partition fault at 2 s for 3 s on stock_store → oversold fail with value > 0
}
#[test] fn memcached_decr_success_oversells() { /* on_zero success → oversold fail */ }
#[test] fn memcached_decr_sold_out_undersells() { /* on_zero sold_out → oversold pass, undersold fail */ }
#[test] fn memcached_decr_saturates() { assert_eq!(memcached_decr(1, 2), 0); assert_eq!(memcached_decr(0, 1), 0); assert_eq!(memcached_decr(5, 2), 3); }
#[test] fn proxysql_pinning_defeats_multiplexing() {
    // pooler proxysql → mysql, checkout replicas 2 × pool 20, pooler backend 10: pinned_share 0 → max backend_connections ≤ 10;
    // pinned_share 1.0 → max pinned_connections == 10 and pool_wait p99 > 5 × the pinned_share-0 run
}
```

  Append crossval cases `nosql-cassandra` (latency p50 ±25%), `kv-memcached-success` (oversold ±20%) and `pool-pinned` (backend connections ±10%).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test nosql`. Expected: FAIL.
- [ ] **Step 3: Implement** per D3/D4. Partition-side choice comes from `box/{id}/partition`, and pin draws from `box/{id}/pin`, both made at init.
- [ ] **Step 4: Verify.** Run Task 3's Step 4 command with `--test nosql`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Broker delivery semantics: NATS, Redis Streams, SQS (exact + flow)

**Files:**
- Create: `sims/flashsale/model/src/delivery.rs`, `sims/flashsale/model/tests/delivery.rs`
- Modify: P2b queue model call sites, `metrics.rs` (`unacked`, `redeliveries_total`, `messages_dropped_total`, `messages_dlq_total`), P5 flow file, `testdata/crossval/flashsale.json`

**Interfaces:**
- Consumes: `QueueTech`, `Delivery` (Task 2); A2 queue events; the worker crash fault (A3).
- Produces: `pub(crate) enum DeliveryRules { Kafka, Rabbitmq, Nats{..}, RedisStreams{..}, Sqs{..} }` with `fn on_deliver(&mut self, msg) -> Deliver`, `fn on_timeout(&mut self, msg) -> Redeliver | Drop(reason) | Dlq`, and `fn can_deliver(&self, unacked: u32) -> bool`. Redpanda maps to `Kafka`.

- [ ] **Step 1: Write the failing tests** `tests/delivery.rs`. Preset 8's design (A1) with the queue tech swapped and a worker crash at 3 s:

```rust
#[test] fn nats_redelivers_after_ack_wait() { /* ack_wait_ms 2000: redeliveries_total > 0; first redelivery time - crash time >= 2 s */ }
#[test] fn nats_max_ack_pending_stalls() { /* max_ack_pending 10, worker paused 3–6 s: unacked plateaus at exactly 10 */ }
#[test] fn nats_max_deliver_drops_without_dlq() { /* poison share 0.01, max_deliver 3: messages_dropped_total{reason="max_deliver"} > 0; messages_dlq_total absent */ }
#[test] fn redis_streams_pel_grows_without_autoclaim() { /* xautoclaim none: unacked > 0 at end; with xautoclaim_ms 1000: unacked == 0 at end */ }
#[test] fn redis_streams_maxlen_drops_unconsumed() { /* maxlen 50, worker paused: messages_dropped_total{reason="maxlen"} > 0 */ }
#[test] fn sqs_visibility_timeout_redelivers_and_redrives() { /* visibility 2000, max_receive_count 2, poison share 0.01: redeliveries_total > 0 and messages_dlq_total > 0; duplicate_orders pass (idempotent consumer) */ }
#[test] fn redpanda_equals_kafka() { /* same seed: result_hash(redpanda) == result_hash(kafka) */ }
```

  Append crossval cases `mq-nats-redelivery` (±25%) and `mq-sqs-visibility` (±25%).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test delivery`. Expected: FAIL.
- [ ] **Step 3: Implement** per D3/D4.
- [ ] **Step 4: Verify.** Run Task 3's Step 4 command with `--test delivery`. Expected: PASS, with goldens unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: New goldens, catalogue conformance vectors, engine assets

**Files:**
- Create: `testdata/goldens/flashsale-catalogue.json`, `testdata/conformance/flashsale-catalogue.json`
- Modify: `sims/flashsale/model/tests/conformance.rs`

**Interfaces:**
- Produces:
  - **Goldens:** one case per new behaviour, using the existing `{cases:[{name, request}]}` format, filled by `make goldens`: `lb-ewma`, `lb-peak-ewma`, `lb-ring-hash`, `lb-maxconn`, `dsql-vitess-hot-row`, `dsql-cockroachdb`, `dsql-aurora`, `dsql-aurora-dsql`, `dsql-spanner`, `nosql-cassandra-v2`, `nosql-aerospike-partition`, `kv-memcached-success`, `kv-memcached-sold-out`, `pool-proxysql-pinned`, `mq-nats`, `mq-redis-streams`, `mq-sqs`. All use seed `000000000000002a`.
  - **Conformance:** the P2a A8 format, plus a per-case `"real": true|false`. `real: true` marks a case that the Task 21 e2e also runs on real infra (model-only variants are `false`). Case names are prefixed by tech, for example `mysql-p1-rr-silent-lost-update`, `cockroachdb-p1-40001`, `memcached-success-oversells` and `lb-haproxy-p4`. One case per D9 row whose effect a check or counter can express.

- [ ] **Step 1: Write the data files.** Set the golden `request`s; leave `result_hash`, `output_hash`, `events_processed` and `engine_version` absent. Then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/goldens/flashsale-catalogue.json testdata/conformance/flashsale-catalogue.json`.
- [ ] **Step 2: Write the failing test** in `conformance.rs`: `#[test] fn catalogue_conformance_vectors_hold()`, the same loop as `conformance_vectors_hold`, over the new file (it ignores `real`).
- [ ] **Step 3: Run** `cargo test --locked --release -p failcraft-sim-flashsale --test conformance && cargo test --locked -p failcraft-registry --test golden`. Expected: the conformance test PASSES (behaviours landed in Tasks 3–6). The golden test FAILS on the new file's missing hashes.
- [ ] **Step 4: Fill the goldens.**
  1. Run `make goldens`.
  2. Run `git diff --stat testdata/goldens/`. Expected: only `flashsale-catalogue.json` appears (it is untracked, so `git status --short testdata/goldens` shows `?? …catalogue.json` and nothing else).
  3. If any other golden changed, stop and report (Global Constraints).
- [ ] **Step 5: Run the full cross-target check:** `PATH=/opt/homebrew/bin:$PATH make test && PATH=/opt/homebrew/bin:$PATH make e2e` (wasm, engine-client and browsers iterate every golden file). Then run `make cli-wasm`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Real-mode plumbing: (kind, tech) registry, opt-in, arm64, footprint rule, dependencies

**Step 0:** confirm A6–A10 in the landed code, and record P6c's actual `StockStore`, `StoreClient`, `Poller` and queue names.

**Files:**
- Create: `cli/internal/flashsale/registry.go`, `cli/internal/flashsale/catalogue_test.go`, `cli/internal/deps/deps.go`, `services/internal/deps/deps.go`
- Modify: `cli/internal/flashsale/{design.go,render.go}`, `cli/internal/images/{images.go,images.json}`, `cli/internal/preflight/preflight.go` (+ test), `cli/internal/stack/{service.go,compose.go}` (+ test), `cli/cmd/failcraft/up.go`, `cli/go.mod`, `cli/go.sum`, `services/go.mod`, `services/go.sum`

**Interfaces:**
- Produces:
  - `type KindTech struct{ Kind, Tech string }`.
  - `func techOf(b Box) string`: the box's `tech`, or `defaultTech[kind]`, or `""`. Defaults: `load_balancer` nginx, `cache_kv` valkey, `connection_pooler` pgbouncer, `distributed_sql` yugabytedb, `nosql` dynamodb, `cdn` varnish, `bot_filter` crowdsec, `rate_limiter` nginx_envoy, `gateway` envoy_gateway. `queue_stream` has no default (A1).
  - `type renderFn func(r *renderer, b Box) ([]stack.Service, error)`.
  - `func register(k KindTech, fn renderFn)`; it panics on a duplicate, at init only.
  - `func RealSupport() []KindTech`: the sorted registered keys plus P6a/P6c's kinds.
  - `Services` first looks up `renderers[KindTech{b.Kind, techOf(b)}]`, then falls back to the existing switch.
  - `Unsupported()` line: `box <id>: <kind> tech <t> has no real-mode implementation yet (simulation only)`. When `t == ""`, it keeps P6a's wording.
  - `func storePort(kind, tech string) int` (D8), used by `proxies()`.
  - `images.Image.OptIn string` (json `opt_in,omitempty`); `func (t Table) HasPlatform(name, platform string) bool`.
  - `stack.Service.Platform string` → Compose `platform`.
  - `preflight.Facts` += `OptIn []string`, `EmulateAMD64 bool`, `Arch string`, `MemTotal int64`.
  - `up` flags `--opt-in` (comma list) and `--emulate-amd64`.
  - `stack.Secrets` += `MySQLRoot`, `MySQLApp` and `Etcd` (32 hex each; generated on load when absent from an older state file).

- [ ] **Step 1: Pin the dependencies and images.**
  - Run `go get` in `cli/` and `services/` for every Go module in the Tech Stack.
  - Write `deps.go` in each module: blank imports that keep them in `go.mod`, with the comment `// ponytail: pins P9 modules for parallel tasks; Task 21 deletes this file`.
  - Add every D6 image to `images.json` (`tag`, `license`, `opt_in`).
  - Run `cd cli && go run ./cmd/pin-images`. Expected: every new entry gains `ref` and `sizes`; `vitess` has no `linux/arm64` size.
- [ ] **Step 2: Write the failing tests:**

```go
func TestTechOfDefaults(t *testing.T)            // lb without tech → "nginx"; lb tech "haproxy" → "haproxy"; postgres → ""
func TestUnsupportedNamesKindAndTech(t *testing.T) // lb tech "traefik" (unregistered) → exactly "box lb: load_balancer tech traefik has no real-mode implementation yet (simulation only)"
func TestCatalogueGate(t *testing.T)            // reads ../../../testdata/flashsale/catalogue.json: every entry with real.docker in {P6a,P6b,P6c} is in RealSupport();
                                                // every RealSupport() key is a manifest entry (no unknown techs)
func TestStorePortPerTech(t *testing.T)         // postgres 5432, mysql 3306, tidb 4000, yugabytedb 5433, cockroachdb 26257
func TestPreflightOptIn(t *testing.T)           // svc image cockroachdb, no opt-in → Refused; item text exactly
                                                // "cockroachdb is source-available (CockroachDB Software License); re-run with --opt-in cockroachdb"; OptIn ["cockroachdb"] → not refused
func TestPreflightArm64(t *testing.T)           // Arch arm64, image vitess → Refused "vitess has no linux/arm64 image; re-run with --emulate-amd64 (slow x86 emulation)";
                                                // EmulateAMD64 → Warn "vitess runs under x86 emulation: slow, and timings will not match native" and the service Platform "linux/amd64"
func TestPreflightOneDistributedSQL(t *testing.T) // two distributed_sql boxes, MemTotal 16 GiB → Refused "16 GB machines run one distributed SQL database at a time (found: dsql-a, dsql-b)"; 32 GiB → no item
func TestComposePlatform(t *testing.T)          // Platform "linux/amd64" → compose service "platform": "linux/amd64"; "" → key absent
```

- [ ] **Step 3: Run** `cd cli && go test -race ./internal/flashsale/... ./internal/preflight/... ./internal/stack/... ./internal/images/...`. Expected: FAIL (undefined: `register`, `KindTech`, and so on, which is acceptable here: nothing else edits these packages yet).
- [ ] **Step 4: Implement.** The distributed SQL rule counts `distributed_sql` boxes; MySQL is not one.
- [ ] **Step 5: Verify.** Run `make go-test go-lint` (this is the last time before Task 21 that the module-wide target runs; it needs Task 2's engine). Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: MySQL real mode (store dialect, migrations, snapshot, own instance)

**Files:**
- Create: `services/internal/checkout/mysql_store.go` (+ `mysql_store_integration_test.go`), `cli/internal/flashsale/{render_mysql.go,render_mysql_test.go,mysql.go,mysql_test.go}`, `cli/internal/flashsale/migrations/mysql/001_init.sql`, `cli/e2e/catalogue_data_test.go`, `cli/e2e/catalogue_helpers_test.go`
- Modify: `services/internal/checkout/{config.go,server.go}` (choose the store by `FAILCRAFT_CONFIG.store_dialect: "pg" | "mysql"`), `cli/cmd/failcraft/up.go` (`--mysql DSN`)

**Interfaces:**
- Consumes: `StockStore` (A7), `StoreClient` (A7), `owninstance.CheckDSN` (A6), `storePort` (Task 8), and the manifest's `mysql.strategies`.
- Produces:
  - `checkout.NewMySQLStore(db *sql.DB, strat Strategy, iso sql.IsolationLevel, limit string, direct bool, appTime func() time.Duration, onAcquire func(time.Duration)) *MySQLStore`, which implements `StockStore`;
  - `flashsale.MySQLClient`, which implements `StoreClient` (`Reset`, `Gauges`, `Snapshot`, `Close`) over `database/sql`;
  - `func MigrateMySQL(ctx context.Context, rootDSN, appPassword string) error`;
  - e2e helpers `swapBox(t, design []byte, id string, box map[string]any) []byte`, `withTech(t, design []byte, id, tech string) []byte` and `modelStatus(t, design, scenario []byte, seed, check string) string` (runs the exact engine through `cli/internal/engine`).

- [ ] **Step 1: Write the failing tests:**

```go
// services (integration, testcontainers with the images.json mysql ref)
func TestMySQLNaiveRRLosesUpdatesSilently(t *testing.T)  // two attempts interleaved with barriers at REPEATABLE READ, stock 1: both Result.Outcome "ok", final stock 0, 2 orders, no Code
func TestMySQLConditionalUpdateNeverOversells(t *testing.T) // 50 concurrent attempts, stock 10: 10 ok, 40 sold_out
func TestMySQLDeadlockMapsToCode(t *testing.T)           // gap-lock deadlock (two FOR UPDATE on a missing key, then inserts): one Result.Code == "deadlock"
func TestMySQLStrategiesMatchCatalogue(t *testing.T)     // every manifest mysql.strategies tag parses via ParseStrategy and runs one Reserve without "unsupported"
// cli
func TestRenderMySQL(t *testing.T)            // image = images.json mysql ref; Command has "--max-connections=<max_connections+3>"; health "mysqladmin ping -h 127.0.0.1"; volume target /var/lib/mysql; proxy upstream 3306
func TestMySQLSecondRunStartsClean(t *testing.T) // integration: Reset after a run → stock = scenario stock, 0 orders, 0 idempotency keys
func TestOwnMySQLRefusesRemoteHost(t *testing.T) // --mysql mysql://u:p@8.8.8.8:3306/x → error "--mysql: only localhost or private addresses are allowed", nothing started
func TestOwnMySQLTouchesOnlyItsDatabase(t *testing.T) // integration: pre-existing db "keep" with a table; up + run + down --purge → "keep" unchanged, failcraft_flashsale gone
// e2e (cli/e2e/catalogue_data_test.go)
func TestMySQLSwapPreset1OversellsWithout40001(t *testing.T) // preset 01, pg → mysql (isolation repeatable_read): oversold fail; sumCounter(errors_total{box="checkout",code="40001"}) == 0; modelStatus == "fail"
func TestMySQLSwapPreset4NeverOversells(t *testing.T)
```

- [ ] **Step 2: Add stubs**, then run `cd services && go test -race -tags integration -run MySQL ./internal/checkout/...` and `cd cli && go test -race -run 'MySQL|RenderMySQL' ./internal/flashsale/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
  - The `001_init.sql` MySQL dialect has the same tables and columns as the Postgres migration.
  - The SQL uses D8's `SYSDATE(6)` and codes.
  - Isolation is set per transaction with `sql.TxOptions`.
  - `app_time` placement matches `PGStore` (ruling P6a-9).
  - The render uses `MYSQL_ROOT_PASSWORD` from `Secrets.MySQLRoot`, the app user from `MySQLApp`, and an inline `my.cnf` with `max_connections` and `innodb_deadlock_detect=ON`.
- [ ] **Step 4: Verify.** Run the Step 2 commands, then `FAILCRAFT_PROJECT=failcraft-p9-a PATH=/opt/homebrew/bin:$PATH make cli services-image && cd cli && go test -tags e2e -count=1 -run 'TestMySQL' ./e2e/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: MySQL-wire alternatives: ProxySQL, TiDB, Vitess (opt-in)

**Step 1 (verify):** inspect each pinned image for its health command, ports and config paths (`docker run --rm --entrypoint sh <ref> -c 'command -v curl wget mysqladmin'`, plus the image docs). Record the findings.

**Files:**
- Create: `cli/internal/flashsale/{render_proxysql.go,render_tidb.go,render_vitess.go}` (+ tests), `cli/internal/run/poll_proxysql.go` (+ test)
- Modify: `services/internal/checkout/config.go` (`PinnedShare float64`: that share of new DB connections runs `SET @failcraft_pin = 1` after connect), `cli/e2e/catalogue_data_test.go`

**Interfaces:**
- Consumes: `MySQLStore`, `MySQLClient` (Task 9), `register`, `storePort`, preflight opt-in (Task 8).
- Produces: renderers for `{connection_pooler, proxysql}`, `{distributed_sql, tidb}` (services `<id>-pd`, `<id>-tikv`, `<id>`) and `{distributed_sql, vitess}` (one `vttestserver` container, `opt_in` vitess, amd64), plus a `ProxySQLPoller`: admin port 6032, `stats_mysql_connection_pool.ConnUsed` summed → `backend_connections{box}`.

- [ ] **Step 2: Write the failing tests:**

```go
func TestRenderProxySQLPoolsMySQLFamily(t *testing.T) // inline proxysql.cnf: mysql_servers → the store host:storePort; mysql_users app; hostgroup 0; checkout's stock_store DSN → proxysql:6033
func TestRenderTiDBThreeServices(t *testing.T)        // pd, tikv, tidb with depends_on service_healthy chain; checkout dialect "mysql"; proxy upstream 4000
func TestRenderVitessIsOptInAmd64(t *testing.T)       // preflight without --opt-in vitess → Refused; on arm64 without --emulate-amd64 → Refused
func TestProxySQLPollerMapsConnUsed(t *testing.T)     // fake admin rows ConnUsed 3 and 4 → backend_connections{box="pool"} == 7
// e2e
func TestProxySQLPinningDefeatsMultiplexing(t *testing.T) // pinned_share 0 → max backend_connections ≤ pooler backend limit; 1.0 → ≥ checkout replicas × pool_size
func TestTiDBSwapPreset4NeverOversells(t *testing.T)      // FAILCRAFT_E2E_HEAVY
func TestVitessSwapPreset4NeverOversells(t *testing.T)    // FAILCRAFT_E2E_HEAVY (+ FAILCRAFT_EMULATE on arm64)
```

- [ ] **Step 3: Add stubs and run** `cd cli && go test -race -run 'ProxySQL|TiDB|Vitess' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Verify.** Run Step 3's command, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-a FAILCRAFT_E2E_HEAVY=1 go test -tags e2e -count=1 -run 'TestProxySQL|TestTiDB|TestVitess' ./e2e/...` (one heavy stack at a time). Expected: PASS, or Vitess skipped on arm64 with the D10 reason.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: PG-wire alternatives: YugabyteDB, CockroachDB (opt-in)

**Step 1 (verify):** check the image health commands and flags. YugabyteDB READ COMMITTED needs `yb_enable_read_committed_isolation=true` (research: without it, RC silently becomes snapshot isolation and returns 40001). CockroachDB runs `start-single-node`. Its `--insecure` mode is allowed only because the port is bound to the Compose network and published on `127.0.0.1` (D6 of P6a); comment this in the code.

**Files:**
- Create: `cli/internal/flashsale/{render_yugabytedb.go,render_cockroachdb.go}` (+ tests)
- Modify: `cli/e2e/catalogue_data_test.go`

**Interfaces:**
- Consumes: `PGStore`, the P6a migrations, `storePort`, opt-in.
- Produces: renderers `{distributed_sql, yugabytedb}` and `{distributed_sql, cockroachdb}`; checkout dialect `"pg"`.

- [ ] **Step 2: Write the failing tests:**

```go
func TestRenderYugabyteEnablesReadCommitted(t *testing.T) // command contains "yb_enable_read_committed_isolation=true"; proxy upstream 5433
func TestRenderCockroachSingleNode(t *testing.T)          // "start-single-node"; port 26257; opt_in cockroachdb enforced by preflight
func TestPGMigrationsApplyOnYugabyteAndCockroach(t *testing.T) // integration, heavy: Migrate succeeds; Snapshot returns the scenario stock
// e2e (FAILCRAFT_E2E_HEAVY)
func TestYugabyteSwapPreset4NeverOversells(t *testing.T)
func TestCockroachSwapPreset1RetriesInsteadOfOverselling(t *testing.T) // preset 01, serializable: oversold pass; errors_total{box="checkout",code="40001"} > 0
```

- [ ] **Step 3: Add stubs and run** `cd cli && go test -race -run 'Yugabyte|Cockroach' ./internal/flashsale/...`. Expected: FAIL by assertion.
- [ ] **Step 4: Implement.** If a P6a migration statement is unsupported by one of them, add a dialect-neutral rewrite of that statement and note it in the report. Never fork the file per database.
- [ ] **Step 5: Verify.** Run Step 3's command, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-c FAILCRAFT_E2E_HEAVY=1 go test -tags e2e,integration -count=1 -run 'Yugabyte|Cockroach' ./...`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Patroni HA on Docker and the failover key effect

**Files:**
- Create: `cli/internal/flashsale/patroni/Dockerfile`, `cli/internal/flashsale/{render_patroni.go,render_patroni_test.go}`, `cli/internal/faults/patroni.go` (+ test)
- Modify: `Makefile` (`patroni-image` target, added to `.PHONY`), `cli/internal/flashsale/render.go` (the postgres renderer delegates to Patroni when the box has replicas on Docker), `cli/e2e/catalogue_data_test.go`

**Interfaces:**
- Consumes: P2b `replicas`/`replication` (A1), P2c `failover` fault (A3), `faults.Runner` (A6), `Secrets.Etcd`.
- Produces:
  - Services `<id>-etcd-{0,1,2}`, `<id>-{0..replicas}` (Patroni nodes, image `failcraft-patroni:dev`, `pull_policy: never`) and `<id>` (HAProxy: `:5000` routes to the node whose `GET :8008/primary` is 200).
  - `synchronous_mode: true` when `replication: sync`.
  - `func KillPatroniLeader(ctx context.Context, d docker.Client, project, box string) (string, error)`: asks any node's `GET /cluster` for the leader, then `compose kill`s it and returns its name. A `failover` fault on a Patroni store routes here.

- [ ] **Step 1: Write the failing tests:**

```go
func TestRenderPatroniTopology(t *testing.T)   // replicas 2 → 3 etcd + 3 nodes + 1 haproxy; checkout DSN host = <id> port 5000 via Toxiproxy; synchronous_mode follows replication
func TestPatroniDockerfilePinsBase(t *testing.T) // Dockerfile FROM line == images.json postgres ref (digest); USER is non-root
func TestKillPatroniLeaderPicksLeader(t *testing.T) // fake /cluster JSON with leader "pg-1" → kills "pg-1"
// e2e (FAILCRAFT_E2E_HEAVY)
func TestPatroniAsyncFailoverLosesCommits(t *testing.T) // preset 04 + payment, replicas 2 async, failover at 3000 ms; seeds 1..3: at least one run has payment_order_match fail with ≥ 1 orphan capture
func TestPatroniSyncFailoverKeepsCommits(t *testing.T)  // same with replication sync: payment_order_match pass for all three seeds
```

- [ ] **Step 2: Add stubs and run** `cd cli && go test -race -run 'Patroni' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.** The Dockerfile is FROM the pinned `postgres` digest, installs Patroni (latest 4.x, recorded) in a venv, and runs as `postgres`. The `patroni.yml` is rendered inline. The Makefile target is `docker build -t failcraft-patroni:dev cli/internal/flashsale/patroni`.
- [ ] **Step 4: Verify.** Run Step 2's command, then `make patroni-image && cd cli && FAILCRAFT_PROJECT=failcraft-p9-c FAILCRAFT_E2E_HEAVY=1 go test -tags e2e -count=1 -run 'TestPatroni' ./e2e/...`. Expected: PASS. If async loss does not reproduce in three seeds, raise write load (buyers 4000) once, record both runs, and never weaken the sync test.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Cache and NoSQL real mode: Redis 8, Memcached, DynamoDB Local (opt-in)

**Files:**
- Create: `services/internal/checkout/{memcached_store.go,dynamo_store.go}` (+ integration tests), `cli/internal/flashsale/{render_redis.go,render_memcached.go,render_dynamodb.go}` (+ tests), `cli/e2e/catalogue_kv_test.go`
- Modify: `services/internal/checkout/{config.go,server.go}` (dialects `memcached`, `dynamodb`)

**Interfaces:**
- Consumes: the KV pattern (A2/A7: stock in KV, orders in `order_store` Postgres), `MemcachedDecr` (Task 2), P2b NoSQL strategies (conditional, bucketed).
- Produces:
  - `NewMemcachedStore(mc *memcache.Client, orders *PGStore, onZero string) *MemcachedStore`.
  - `NewDynamoStore(cli *dynamodb.Client, orders *PGStore, strat Strategy) *DynamoStore`: `UpdateItem SET stock = stock - :q` with `ConditionExpression "stock >= :q"`; bucketed stock = N items `sku#b`.
  - The DynamoDB client uses `BaseEndpoint` = the stack's private `http://<id>:8000`, region `local`, static credentials `failcraft/failcraft`. The constructor refuses any non-private host (SSRF guard).
  - The Redis renderer reuses P6c's Valkey renderer with the `redis` image and `redis-server`.

- [ ] **Step 1: Write the failing tests:**

```go
func TestMemcachedDecrClampAmbiguity(t *testing.T)   // integration: stock 1, two decrs → 0, 0; onZero "success" → 2 ok; "sold_out" → 0 ok (first buyer told sold out)
func TestDynamoConditionalNeverOversells(t *testing.T) // integration (opt-in image): 50 attempts, stock 10 → 10 ok
func TestDynamoRefusesPublicEndpoint(t *testing.T)   // BaseEndpoint https://dynamodb.us-east-1.amazonaws.com → error, no request made
func TestRenderRedisUsesRedisImage(t *testing.T)     // cache_kv tech redis → images.json redis ref, command redis-server
func TestKVSecondRunStartsClean(t *testing.T)        // integration per store: Reset → stock = scenario, keys of the previous run gone (flush scoped to the failcraft: prefix / table recreate)
// e2e
func TestRedisSwapPreset8KeyEffect(t *testing.T)     // P6c's preset-8 assertions with cache tech redis
func TestMemcachedSuccessOversells(t *testing.T)     // oversold fail; modelStatus == "fail"
func TestMemcachedSoldOutUndersells(t *testing.T)    // undersold warn (estimate) with value > 0; oversold pass
func TestDynamoLocalSwapNeverOversells(t *testing.T) // --opt-in dynamodb-local; oversold pass. Log: "DynamoDB Local ignores throughput: the per-item write limit is model-only"
```

- [ ] **Step 2: Add stubs and run** `cd services && go test -race -tags integration -run 'Memcached|Dynamo' ./internal/checkout/...` and `cd cli && go test -race -run 'Redis|Memcached|Dynamo' ./internal/flashsale/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify.** Run the Step 2 commands, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-a go test -tags e2e -count=1 -run 'TestRedis|TestMemcached|TestDynamo' ./e2e/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Kafka and Redpanda (opt-in) on Docker

**Files:**
- Create: `services/internal/queue/kafka.go` (+ integration test), `cli/internal/flashsale/{render_kafka.go,render_redpanda.go}` (+ tests), `cli/internal/run/poll_kafka.go` (+ test), `cli/e2e/catalogue_messaging_test.go`

**Interfaces:**
- Consumes: `queue.Producer`/`queue.Consumer` (A7), and P2b's queue fields (`partitions`, consumer group protocol, idempotent producer).
- Produces:
  - `queue.NewKafka(brokers []string, topic, group string, partitions int, idempotent bool, protocol string) (Producer, Consumer, error)` (franz-go; key = SKU).
  - Kafka renders as a single KRaft broker; Redpanda reuses the Kafka adapter.
  - `KafkaPoller`: `kadm.Lag` → `consumer_lag{box}`; `queue_depth{box}` = end offsets − committed.
  - Reset: delete and recreate the topic, and delete the group.

- [ ] **Step 1: Write the failing tests:**

```go
func TestKafkaProducesKeyedBySKU(t *testing.T)     // integration: 100 messages for one SKU on 6 partitions all land on one partition
func TestKafkaSecondRunStartsClean(t *testing.T)   // integration: after Reset, end offsets 0 and the group has no committed offsets
func TestRenderKafkaKRaftSingleNode(t *testing.T)  // env KAFKA_PROCESS_ROLES=broker,controller; listener on the compose network; health uses the image's kafka-topics.sh --list
func TestRenderRedpandaIsOptIn(t *testing.T)       // preflight refuses without --opt-in redpanda
// e2e
func TestKafkaSwapPreset8Checks(t *testing.T)      // preset 08 with queue tech kafka: P6c's preset-8 assertions hold
func TestKafkaHotPartitionLag(t *testing.T)        // partitions 6, one SKU: one partition holds ≥ 90% of produced messages (admin offsets); consumer_lag > 0 during the spike
func TestRedpandaSwapPreset8Checks(t *testing.T)   // FAILCRAFT_E2E_HEAVY, --opt-in redpanda
```

- [ ] **Step 2: Add stubs and run** `cd services && go test -race -tags integration -run Kafka ./internal/queue/...` and `cd cli && go test -race -run 'Kafka|Redpanda' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify.** Run the Step 2 commands, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-b go test -tags e2e -count=1 -run 'TestKafka|TestRedpanda' ./e2e/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: NATS JetStream, Redis Streams, ElasticMQ

**Files:**
- Create: `services/internal/queue/{nats.go,redisstreams.go,sqs.go}` (+ integration tests), `cli/internal/flashsale/{render_nats.go,render_redisstreams.go,render_elasticmq.go}` (+ tests), `cli/internal/run/{poll_nats.go,poll_redisstreams.go,poll_sqs.go}` (+ tests)
- Modify: `cli/e2e/catalogue_messaging_test.go`

**Interfaces:**
- Consumes: `Delivery` (Task 2), `queue` interfaces (A7), the Valkey image (A7) for Redis Streams.
- Produces:
  - `queue.NewNATS(url, stream, durable string, d DeliveryNATS) (…)`: `AckWait`, `MaxDeliver`, `MaxAckPending`; `Nats-Msg-Id` = idempotency key.
  - `queue.NewRedisStreams(addr, stream, group string, d DeliveryRedis) (…)`: `XADD MAXLEN ~`, `XREADGROUP`, and an `XAUTOCLAIM` loop when `xautoclaim_ms` is set.
  - `queue.NewSQS(endpoint, queue string, d DeliverySQS) (…)`: visibility timeout and a redrive policy to `<queue>-dlq`. The endpoint is checked as private (SSRF guard).
  - Pollers:
    - NATS consumer info `NumAckPending` → `unacked`, `NumRedelivered` → `redeliveries_total`;
    - `XPENDING` count → `unacked`;
    - `ApproximateNumberOfMessagesNotVisible` → `unacked`, and the DLQ depth → `messages_dlq_total`.
  - Reset: recreate the stream/consumer, `DEL` the stream key, and purge both queues.

- [ ] **Step 1: Write the failing tests:**

```go
func TestNATSConsumerHonoursDeliveryParams(t *testing.T)    // integration: consumer config AckWait 2s, MaxAckPending 10, MaxDeliver 3 as configured
func TestRedisStreamsAutoclaimRecoversPEL(t *testing.T)     // integration: consumer A reads 5 and dies; with xautoclaim 500 ms consumer B acks all 5 within 2 s
func TestSQSVisibilityRedeliversAndRedrives(t *testing.T)   // integration: unacked message visible again after visibility; after max_receive_count lands in -dlq
func TestMessagingSecondRunStartsClean(t *testing.T)        // integration, all three: Reset → depth 0, unacked 0
// e2e
func TestQueueSwapsPreset8Checks(t *testing.T)              // subtests nats, redis_streams, sqs: P6c's preset-8 assertions hold
func TestNATSMaxAckPendingStalls(t *testing.T)              // worker paused (Docker pause on the queue_consumer role) 3–6 s, max_ack_pending 10: max unacked == 10
func TestRedisStreamsPELGrowsWhenConsumerDies(t *testing.T) // worker killed, no xautoclaim: unacked > 0 at end
func TestSQSVisibilityTimeoutRedelivers(t *testing.T)       // worker killed mid-job: redeliveries_total > 0; duplicate_orders pass
```

- [ ] **Step 2: Add stubs and run** `cd services && go test -race -tags integration -run 'NATS|RedisStreams|SQS|Messaging' ./internal/queue/...` and `cd cli && go test -race -run 'NATS|RedisStreams|ElasticMQ' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify.** Run the Step 2 commands, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-b go test -tags e2e -count=1 -run 'TestQueueSwaps|TestNATS|TestRedisStreams|TestSQS' ./e2e/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 16: Debezium Server CDC

**Files:**
- Create: `cli/internal/flashsale/{render_debezium.go,render_debezium_test.go}`, `cli/internal/run/poll_walslot.go` (+ test)
- Modify: `cli/internal/flashsale/render.go` (the postgres command gains `-c wal_level=logical -c max_replication_slots=4 -c max_wal_senders=4` when the design has an `outbox_relay` with `mode: cdc`), the P6b own-instance `down` hook, `cli/e2e/catalogue_services_test.go` (create)

**Interfaces:**
- Consumes: `outbox_relay.mode` (A1), the design's queue tech (Tasks 14–15 or P6c's RabbitMQ), and the own-instance hooks (A6).
- Produces:
  - Renderer `{outbox_relay, cdc}` → Debezium Server with an inline `application.properties`: Postgres source, `plugin.name=pgoutput`, slot `failcraft_flashsale`, a publication on the outbox table, the outbox event router SMT, and the sink per queue tech (Kafka, RabbitMQ, NATS JetStream, Redis Streams).
  - `WALSlotPoller`: `pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn)` for the slot → `wal_retained_bytes{box}`.
  - Reset: stop the connector, drop and recreate the slot, delete the offsets file, start.
  - `down` on an own-instance target runs `SELECT pg_drop_replication_slot('failcraft_flashsale')` when the slot exists.

- [ ] **Step 1: Write the failing tests:**

```go
func TestRenderDebeziumSinkFollowsQueueTech(t *testing.T) // kafka → debezium.sink.type=kafka; rabbitmq → rabbitmq; nats → nats-jetstream; redis_streams → redis
func TestPostgresGetsLogicalWALOnlyWithCDC(t *testing.T)  // cdc relay → wal_level=logical in the command; polling relay → absent
func TestDebeziumSecondRunStartsClean(t *testing.T)       // integration: after Reset, slot restart_lsn is current and no outbox rows replay
func TestDownDropsReplicationSlot(t *testing.T)           // integration, own-instance Postgres: after down, pg_replication_slots has no failcraft_flashsale
// e2e
func TestDebeziumConnectorDownRetainsWAL(t *testing.T)    // Docker pause on Debezium 10 s under load: wal_retained_bytes rises across ≥ 5 consecutive buckets
func TestDebeziumRestartDuplicates(t *testing.T)          // kill + start Debezium mid-run: redeliveries_total{box=<worker>} or duplicates_total > 0 (P6c id); duplicate_orders pass
```

- [ ] **Step 2: Add stubs and run** `cd cli && go test -race -run 'Debezium|LogicalWAL|ReplicationSlot' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify.** Run Step 2's command with `-tags integration`, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-b go test -tags e2e -count=1 -run 'TestDebezium' ./e2e/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 17: Temporal order saga

**Step 1 (verify):** confirm the Temporal CLI image name and entrypoint for `server start-dev` (in-memory, no external DB). Pin it via D6's entry, which Task 8 added with the confirmed name; if Task 8 used a placeholder name, fix that one entry.

**Files:**
- Create: `services/cmd/saga/main.go`, `services/internal/saga/{workflow.go,activities.go}` (+ tests), `cli/internal/flashsale/{render_temporal.go,render_temporal_test.go}`, `cli/internal/run/poll_temporal.go` (+ test)
- Modify: `services/Dockerfile` (adds the `saga` binary), `services/internal/checkout/server.go` (with an `order_saga` link, checkout starts workflow `OrderSaga` with ID = idempotency key instead of calling payment synchronously), `cli/e2e/catalogue_services_test.go`

**Interfaces:**
- Consumes: P2b `order_saga` config (retry attempts and backoff, worker slots) and the `saga` role (A1); the fakepay outage (A6).
- Produces:
  - `saga.OrderSaga(ctx workflow.Context, in Input) (Result, error)`: `Pay` (activity, retry policy from config) → `Confirm`, or `Cancel` + restore on final failure. Activities call `StockStore.Confirm/Cancel` and fakepay.
  - Worker `MaxConcurrentActivityExecutionSize` = the config's worker slots.
  - `TemporalPoller`: `DescribeTaskQueue` approximate backlog → `task_queue_backlog{box}`; activity retries → `retries_total{box}`.
  - Reset: terminate every open workflow in namespace `failcraft`.

- [ ] **Step 2: Write the failing tests:**

```go
func TestOrderSagaCompensatesAfterRetriesExhausted(t *testing.T) // testsuite env: Pay fails 5× with max attempts 5 → Cancel called once, Result "cancelled"
func TestOrderSagaIsIdempotentPerKey(t *testing.T)               // starting the same workflow ID twice → one execution (WorkflowExecutionAlreadyStarted handled as replay)
func TestRenderTemporalDevServer(t *testing.T)                   // command "server start-dev" with namespace failcraft; saga worker service depends_on temporal healthy
func TestTemporalSecondRunStartsClean(t *testing.T)              // integration: Reset → zero open workflows
// e2e (FAILCRAFT_E2E_HEAVY)
func TestTemporalRetriesHammerDownProvider(t *testing.T)         // fakepay outage 2000–6000 ms: retries_total{box=<saga>} > 0, max task_queue_backlog > 0; after settle payment_order_match pass, oversold pass
```

- [ ] **Step 3: Add stubs and run** `cd services && go test -race ./internal/saga/...` and `cd cli && go test -race -run Temporal ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Verify.** Run the Step 3 commands, then `make services-image && cd cli && FAILCRAFT_PROJECT=failcraft-p9-b FAILCRAFT_E2E_HEAVY=1 go test -tags e2e -count=1 -run 'TestTemporal' ./e2e/...`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 18: Edge: CDN (Varnish, nginx `proxy_cache`) and ModSecurity + CRS

**Files:**
- Create: `cli/internal/flashsale/{render_varnish.go,render_nginxcache.go,render_modsecurity.go}` (+ tests), `cli/e2e/catalogue_edge_test.go`
- Modify: `services/internal/checkout/server.go` (P6c's `GET /product/{sku}` increments `origin_requests_total{box=<X-Failcraft-Via>}`; the header is set by the CDN config)

**Interfaces:**
- Consumes: P2c CDN toggles and the `bot_filter.threshold` (A3); P6c product-page GETs and bot profiles (A7).
- Produces:
  - **Varnish:** inline VCL with `backend` = the downstream box; `beresp.ttl` = `ttl_ms`; `beresp.grace` = the SWR window (`swr: off` → 0). Request collapsing is on by default; with `request_collapsing: false`, objects are marked uncacheable for coalescing (`return (pass)` on the waiting-list path, hit-for-miss).
  - **nginx:** `proxy_cache_lock on|off`, `proxy_cache_use_stale updating`, and `proxy_cache_background_update on` only for `swr: async`.
  - **ModSecurity:** `owasp/modsecurity-crs` nginx with `BACKEND`, `BLOCKING_PARANOIA` and `ANOMALY_INBOUND` from `threshold`, using the mapping table written in Step 1 and stored as a Go table with its source URL.
  - All three: `POST` is passed through uncached with no retry (Review Focus 1).

- [ ] **Step 1 (verify):** check the Varnish 9.1 VCL syntax and the CRS env variables against their docs. Write the threshold → paranoia/anomaly table.
- [ ] **Step 2: Write the failing tests:**

```go
func TestRenderVarnishTogglesCollapsingAndGrace(t *testing.T) // ttl/grace values in VCL; collapsing false → hit-for-miss block present; POST → pass
func TestRenderNginxCacheSWRModes(t *testing.T)               // naive → use_stale updating without background_update; async → both; collapsing → proxy_cache_lock on
func TestRenderModSecurityThresholdMapping(t *testing.T)      // each table row → env values
func TestCDNSecondRunStartsClean(t *testing.T)                // integration: Reset bans/purges the cache (varnishadm "ban req.url ~ ." / nginx cache dir wipe via container restart): first request of run 2 is a miss
// e2e
func TestCDNCollapsingShieldsOrigin(t *testing.T)             // subtests varnish, nginx_proxy_cache: collapsing on → origin_requests_total ≤ 5 × TTL expiries; off → ≥ 10 × the collapsing-on count
func TestModSecurityBlocksBotsWithFalsePositives(t *testing.T) // bot share 0.3: requests_total{outcome="blocked"} from bots > 0; strictest threshold → some human buyers blocked (ledger)
```

- [ ] **Step 3: Add stubs and run** `cd cli && go test -race -run 'Varnish|NginxCache|ModSecurity|CDN' ./internal/flashsale/...`. Expected: FAIL by assertion.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Verify.** Run Step 3's command with `-tags integration`, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-c go test -tags e2e -count=1 -run 'TestCDN|TestModSecurity' ./e2e/...`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 19: Load-balancer alternatives and rate limiters

**Files:**
- Create: `cli/internal/flashsale/{render_haproxy.go,render_envoy.go,render_traefik.go,render_apisix.go,render_ratelimit.go}` (+ tests), `cli/e2e/catalogue_lb_test.go`
- Modify: `cli/internal/loadgen/loadgen.go` (header `X-Failcraft-Buyer: <buyer>`, for ring hash), `services/internal/checkout/server.go` (the drain endpoint reports per-replica in-flight as `backend_inflight{backend=<replica>,box=<lb id>}`)

**Interfaces:**
- Consumes: `LbTech`, `algorithm`, `max_conn_per_backend` (Task 2); P2c rate-limiter fields (A3); the Valkey image (A7) for global limits.
- Produces: LB renderers per tech and rate-limiter renderers per tech:
  - **HAProxy:** `balance roundrobin|leastconn|random(2)|hash hdr(X-Failcraft-Buyer)` + `hash-type consistent`; `maxconn <cap>` per server; `retries 0`; no `retry-on`; `option redispatch` absent; `option abortonclose` absent.
  - **Envoy:** static bootstrap `lb_policy ROUND_ROBIN|LEAST_REQUEST|RING_HASH` (hash policy on the header); route `retry_policy` absent; downstream abort does not cancel server work (checkout already runs `context.WithoutCancel`, ruling P6a-11).
  - **Traefik:** file provider, service `loadBalancer.strategy wrr|p2c`, no retry middleware.
  - **APISIX:** standalone `apisix.yaml`, upstream `type roundrobin|chash (key http_x_failcraft_buyer)|ewma|least_conn`, **`retries: 0`**, plus `proxy_ignore_client_abort on` via `nginx_config` snippets.
  - **Rate limiters:**
    - `nginx_envoy`: nginx `limit_req zone … rate=<limit_per_s>r/s burst=<burst>` for per_instance leaky; Envoy + `envoyproxy/ratelimit` + Valkey for the global fixed window, with `failure_mode_deny` = (`backend_failure == fail_closed`).
    - `apisix`: `limit-req` / `limit-count` with `window_type` sliding where supported, and a redis policy for global.
    - `haproxy`: a stick-table `http_req_rate(1s)` sliding window.
    - Every limiter answers 429 with `Retry-After: <window s>`, added by a header rule where it is not native (record which, Step 1).

- [ ] **Step 1 (verify):** check each tech's algorithm keywords, retry defaults and 429/`Retry-After` behaviour against the docs, and update D2 rows where the docs differ.
- [ ] **Step 2: Write the failing tests:**

```go
func TestNoTechRetriesPOST(t *testing.T)           // for each LB/CDN/WAF/limiter tech: rendered config contains its "no retry" form (haproxy "retries 0", apisix "retries: 0", envoy no retry_policy, traefik no retry middleware) and none of the retry keywords
func TestRenderLBAlgorithms(t *testing.T)           // table: (tech, algorithm) → expected config keyword; unsupported pair → Services error naming the D2 validation message
func TestRenderRateLimiterFailMode(t *testing.T)    // fail_closed → failure_mode_deny: true; fail_open → false
func TestRateLimiterSecondRunStartsClean(t *testing.T) // integration: Reset flushes the ratelimit keys in Valkey (prefix-scoped)
// e2e
func TestLBSwapsNeverOversellOrRetryPOST(t *testing.T) // preset 04 × {haproxy, envoy, traefik, apisix}: oversold pass; every ledger request id appears in ≤ 1 order row
func TestHAProxyMaxConnQueues(t *testing.T)            // max_conn_per_backend 4: max backend_inflight ≤ 4 for every backend; checkout replicas stay below threads
func TestFixedWindowBoundaryBurst(t *testing.T)        // Envoy global 100/s, arrivals 400/s for 3 s: max accepted within any 1 s span straddling a window boundary ≥ 180
func TestPerInstanceLimitMultiplies(t *testing.T)      // nginx local 100/s, rate_limiter replicas 2: accepted rate within ±15% of 200/s
func TestRedisFailOpenVsClosed(t *testing.T)           // Valkey paused 2–4 s: fail_open → 0 rate_limited in that span; fail_closed → every request in that span rejected
```

- [ ] **Step 3: Add stubs and run** `cd cli && go test -race -run 'NoTechRetries|RenderLB|RateLimiter' ./internal/...`. Expected: FAIL by assertion.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Verify.** Run Step 3's command with `-tags integration`, then `cd cli && FAILCRAFT_PROJECT=failcraft-p9-c go test -tags e2e -count=1 -run 'TestLBSwaps|TestHAProxy|TestFixedWindow|TestPerInstance|TestRedisFail' ./e2e/...`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 20: Kubernetes renders for every P9 service, and the Traefik gateway

**Step 0:** confirm A9. The live test follows the Kubernetes Global Constraint exactly.

**Files:**
- Create: `cli/internal/k8s/catalogue_p9_test.go`, `cli/internal/k8s/live_p9_test.go` (`//go:build k8s`)
- Modify: P8's add-on table (adds the Traefik chart, pinned version, Gateway API provider on, GatewayClass `traefik`), P8's gateway renderer (`gateway.tech: traefik` → an HTTPRoute whose `parentRefs` name the Traefik Gateway), `k8s.Supported()`

**Interfaces:**
- Consumes: `k8s.Render`, `k8s.Addon`, `k8s.Supported` (A9), `RealSupport` (Task 8), and the manifest.
- Produces: every manifest entry with `real.k8s` set to `P9` renders. Patroni is excluded on k8s: Postgres with replicas → CloudNativePG (P8).

- [ ] **Step 1: Write the failing tests:**

```go
func TestEveryP9ServiceRendersOnK8s(t *testing.T) // for each manifest entry with real.k8s == "P9": minimal design → Render ok; one workload per stack.Service; images by digest;
                                                  // Hardened → runAsNonRoot + drop ALL; no hostPath; Platform amd64 → nodeSelector kubernetes.io/arch: amd64
func TestK8sSupportMatchesManifest(t *testing.T)  // k8s.Supported() ⊇ entries with real.k8s != null
func TestTraefikGatewayRoute(t *testing.T)        // gateway tech traefik → HTTPRoute parentRefs [{name: failcraft-traefik}], retries from the gateway box config, GatewayClass traefik add-on present
// live (build tag k8s; refuses unless KUBECONFIG is absolute, under <repo>/tmp/, and context starts with "kind-failcraft")
func TestTraefikGatewayPreset4OnKind(t *testing.T) // preset 04 + gateway tech traefik on the isolated cluster: oversold pass
func TestLiveGuardRefusesAmbientKubeconfig(t *testing.T) // KUBECONFIG unset or under $HOME/.kube → t.Fatal before any client is built (runs without a cluster)
```

- [ ] **Step 2: Run** `cd cli && go test -race -run 'P9|K8sSupport|TraefikGateway' ./internal/k8s/... && go test -race -tags k8s -run TestLiveGuardRefusesAmbientKubeconfig ./internal/k8s/...`. Expected: FAIL by assertion.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify.**
  1. Run Step 2's commands. Expected: PASS.
  2. Run the live test **only** through `PATH=/opt/homebrew/bin:$PATH make k8s-it TESTS=TestTraefikGatewayPreset4OnKind`, and only if the dispatch allows it (Global Constraints). Otherwise report "live k8s: not run (S1)".
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 21: Catalogue gate closed, real conformance, RAM measurement, docs, nightly CI

**Runs alone, after Tasks 7 and 9–20.**

**Files:**
- Create: `cli/e2e/catalogue_conformance_test.go`
- Delete: `cli/internal/deps/deps.go`, `services/internal/deps/deps.go`
- Modify: `cli/internal/flashsale/catalogue_test.go`, every `render_<tech>.go` (measured `MemEstimateMiB`), `cli/internal/flashsale/render_test.go`; shared root files, re-read first: `Makefile`, `CONTRIBUTING.md`, `README.md`, `.github/workflows/ci.yml`; box MDX "Real mode" sections only where they say a P9 technology is planned or later

**Interfaces:**
- Consumes: everything above.

- [ ] **Step 1: Write the failing tests:**

```go
func TestCatalogueComplete(t *testing.T) // every manifest entry with status default|alternative and real.docker != null is in RealSupport(); every one with real.k8s != null is in k8s.Supported()
func TestCatalogueConformanceOnRealInfra(t *testing.T) // e2e: every case of testdata/conformance/flashsale-catalogue.json with real: true; checks marked estimate are logged and skipped (P6a-15);
                                                       // heavy cases follow D10
func TestNamedSwapsFitProfiles(t *testing.T) // presets 01–10 × each §7.7 named swap: Σ MemEstimateMiB + HeadroomMiB ≤ 7168 (Lean), except designs with a heavy service (D10 list) ≤ 14336 (Full)
```

- [ ] **Step 2: Run** `cd cli && go test -race -run 'TestCatalogueComplete|TestNamedSwapsFitProfiles' ./internal/flashsale/...`. Expected: PASS only if Tasks 9–20 are complete; any gap is listed by the test. Fix the gap in its owning task, not here.
- [ ] **Step 3: Measure RAM.** Run `FAILCRAFT_MEASURE=1 FAILCRAFT_E2E_HEAVY=1 PATH=/opt/homebrew/bin:$PATH make e2e-real`. Set each new `MemEstimateMiB` to `roundUp16(peak × 1.5)` with `// measured <date> on <machine>: peak N MiB`, replacing D6's estimates. Re-run Step 2. Expected: PASS.
- [ ] **Step 4: Delete the two `deps.go` files, then run** `cd cli && go mod tidy && cd ../services && go mod tidy && cd .. && PATH=/opt/homebrew/bin:$PATH make ci`. Expected: exit 0, and `go.mod` keeps every module that real code imports.
- [ ] **Step 5: Docs and CI.**
  - `CONTRIBUTING.md`:
    - the `patroni-image` target;
    - `--opt-in`, `--emulate-amd64`;
    - `FAILCRAFT_E2E_HEAVY` and `FAILCRAFT_EMULATE`;
    - "add a technology" means a manifest entry, plus `TECH_CAPABILITIES` and the TS mirror, plus `render_<tech>.go` with `register`, plus a key-effect e2e test.
  - `README.md`: a real-mode alternatives table generated from the manifest by hand (status, opt-in).
  - `ci.yml`: the nightly `real-mode` job adds `make patroni-image` and the env `FAILCRAFT_E2E_HEAVY=1 FAILCRAFT_EMULATE=1` (amd64 runners need no emulation for Vitess), and raises the time limit to 120 min.
- [ ] **Step 6: Full run.** Run `PATH=/opt/homebrew/bin:$PATH make e2e-real` with heavy tests on. Expected: PASS. Record the per-test wall time in the report.
- [ ] **Step 7:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

One shared working tree: "parallel" means disjoint files (or the compile-safe RED rule inside one package), no interface dependency, and neither task's commands build what the other is editing.

| Group | When | Tasks | Notes |
| --- | --- | --- | --- |
| **G0** | now | **T1** | TS + data only. Runs beside anything except edits to `apps/web/test/`'s shared setup. |
| **G1, Rust lane** | after P2b, P2c, P2d and P5 are complete | **T2 → T3 → T4 → T5 → T6 → T7**, sequential | One crate (`failcraft-sim-flashsale`); a mid-TDD compile error would break the next task. T2 ends with `make cli-wasm`, which unlocks the Go lane. |
| **G2** | after T2, P6b, P6c and P8 | **T8** alone | Owns `images.json`, both `go.mod`s and the registry. Runs beside T3–T7 (Go vs Rust; T8 runs `make go-test` once against T2's engine, so the controller holds T3–T7's builds for that minute or accepts a re-run). |
| **G3, three streams** | after T8, **side by side** | **Stream A (data, `services/internal/checkout`):** T9 → T10 → T13. **Stream B (messaging/services, `services/internal/queue`, `saga`):** T14 → T15 → T16 → T17. **Stream C (config only, `cli`):** T11 → T12 → T18 → T19 | Streams share `cli/internal/flashsale` (one file per tech plus the compile-safe RED rule) and `cli/e2e` (one file per area). They never edit `images.json`/`go.mod` (T8 did). Package-scoped `go test` only. Heavy verification steps are serialized by the controller (Global Constraints). Each stream has its own `FAILCRAFT_PROJECT`. T16 waits for T14 and T15 in its own stream (sink adapters). T10 waits for T9 (MySQL store). |
| **G3 ∥ G1** | yes | — | Go streams never run `make go-test`/`cli-wasm` while G1 is active. T7's final `make cli-wasm` happens between Go steps, and the controller pauses Go verification for it. |
| **G4** | after all of G3 | **T20** | Renders every P9 service on k8s. Can run beside T7 if G1 is still finishing. |
| **G5** | after T7 and G4 | **T21** alone | Module-wide targets, `make ci`, RAM measurement. |

**Not parallel, although files are disjoint:**

- two heavy-stack verification steps (RAM on 16 GB);
- anything beside T21;
- T2–T7 beside any other lane's command that builds the Rust workspace or the wasm engine (P3x `make e2e`, the controller's `make ci`);
- T8 beside any P6b, P6c or P8 task still editing `cli/internal/flashsale`, `preflight` or `images.json`.

## Self-review notes

- **Spec coverage:**
  - Every §12 step 8 item maps to a task:
    - **MySQL:** T9.
    - **ProxySQL:** T10.
    - **HA:** Patroni T12; CloudNativePG is P8, checked by T20/T21.
    - **YugabyteDB:** T11. **TiDB:** T10. **Vitess and CockroachDB (opt-in):** T10, T11.
    - **Memcached and DynamoDB Local:** T13.
    - **Kafka, Redpanda:** T14. **NATS, Redis Streams, ElasticMQ:** T15. RabbitMQ is P6c (A7).
    - **Debezium:** T16. **Temporal:** T17.
    - **Varnish, nginx `proxy_cache`, ModSecurity + CRS:** T18. CrowdSec, waiting room and lottery are P6c (A7).
    - **Rate limiters and the LB/gateway alternatives:** T19, plus Traefik gateway T20.
  - "Models for model-only boxes": T3–T6 (Aurora, Aurora DSQL, Spanner, RDS Proxy, Cassandra LWT, Aerospike AP, peak-EWMA). DNS/GSLB, node autoscalers and the CDN vendors belong to P2c/P2d, as the matrix records.
  - §7.7 rules are each covered:
    - **Opt-in images:** T8.
    - **arm64 emulation:** T8.
    - **Kubernetes-only boxes:** P8, with Traefik checked in T20.
    - **Named swaps:** T9–T19 e2e, plus T21 `TestNamedSwapsFitProfiles`.
  - The §8.7 rule "one distributed SQL on 16 GB" is in T8.
- **Step scan:** every test step names its tests and assertions; every code step names its signature and file; every verification step has a command and the expected outcome. Vendor facts the research does not pin (config keywords, health commands, image entrypoints) are explicit "verify" steps whose results the report records, never silent guesses.
- **Type consistency:** these names match across tasks:
  - `KindTech`, `register`, `techOf`, `RealSupport` and `storePort` (T8 → T9–T21);
  - `TECH_CAPABILITIES` (T2 → T3–T6, TS mirror);
  - `MySQLStore`/`MySQLClient` (T9 → T10);
  - `Delivery` variants (T2 → T6, T15);
  - the metric IDs from D5 (T3–T6 ↔ T10, T14–T19).
- **Review Focus:** each of the five items has a named test in its owning task (T19; T8; T9, T13–T18; T9, T16; T8, T21).
- **Proportion:** the plan pins decisions (manifest, `tech` fields, capability rows, model rules with constants, images, key effects) and test names with assertions. It gives signatures, not bodies. The only code blocks are the manifest format and test outlines.
