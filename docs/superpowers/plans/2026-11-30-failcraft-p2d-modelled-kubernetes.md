# Failcraft P2d: Modelled Kubernetes Boxes — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the seven Kubernetes boxes of spec §7.3 (cluster, deployment, autoscaler, health probes, gateway, service mesh, chaos) to the exact FlashSale engine. They become schema types, validation rules, deterministic models, presets with stories, goldens and workspace UI. Everything is pure simulation, and no real Kubernetes is involved.

**Architecture:**

- New box kinds and link roles are appended to the landed `failcraft-schema` flashsale module.
- Each Kubernetes behaviour lives in its own file under `sims/flashsale/model/src/k8s/`:
  - **Pure state machines** (HPA maths, scheduler, rollout controller, CrashLoopBackOff, KEDA): one file each, unit-tested on their own.
  - **Wiring** (pods, probes, chaos, mesh): `impl FlashSale` blocks that sit in the same directory.
- `model.rs`, `validate.rs` and `entities.rs` get only thin, additive hooks:
  - one `Event::K8s(K8sEvent)` variant;
  - one `FlashSale.k8s: Option<Box<K8sState>>` field;
  - a `Target::Pods` / `Target::Gateway` arm in `route`;
  - one validation call.
- A design with no Kubernetes box takes exactly the P2a code path. Every existing golden stays byte-identical.
- Pods are the P2a `Replica` (threads + pool), created and destroyed at runtime. A deployment-managed checkout has no static replicas; load balancers route to its ready endpoints.

**Tech Stack:** Rust 1.99.1 (edition 2024), serde + schemars 1.2, the engine-core re-exports (`Xoshiro256PlusPlus`, `rand_core`), libm 0.2. TypeScript 5.9, Vitest 5, React Flow (`@xyflow/react`), Playwright 1.65. Node 26. No new crates or npm packages.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §7.3 (Kubernetes table), §7.5 (service metrics: CPU per pod, pods ready), §7.6 (GitHub, Zalando, Shopify BFCM, Uber, liveness stories), §7.7 (typed roles, faults target roles, Kubernetes-only boxes), §8.4 (determinism, pod lifecycle and HPA control loop as state machines). **Research:** [`docs/research/2026-11-29-tech-compute.md`](../../research/2026-11-29-tech-compute.md). **Roadmap:** [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md), row P2d (depends on P2a; runs alongside P2b). **Prior plan (conventions, landed API):** [`2026-11-29-failcraft-p2a-flashsale-core.md`](2026-11-29-failcraft-p2a-flashsale-core.md).

**Out of scope:**

- **P8:** real Kubernetes (kind, Helm, metrics-server, Istio, KEDA, Chaos Mesh).
- **P5:** flow models of these boxes.
- **P2b / P2c:** the scenario fault timeline. P2b owns `Scenario.faults` (`Fault { at_ms, target: Role, kind: FaultKind }`, `src/faults.rs`), so P2d's chaos types are named `ChaosTarget` / `ChaosFault` to avoid the name clash. P2c decides whether to fold chaos network faults into `FaultKind`; until then the chaos box is the only source of network faults and pod kills.
- **Model refinements left for later:** Argo canary traffic weights (blue-green is expressible as surge 100% / unavailable 0%), VPA, memory pressure and OOM kills, node scale-down, load-balancer flow limits / `maxconn`, and Istio ambient's ztunnel/waypoint split (the mesh is modelled as one sidecar per pod).

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Read-only `git status` / `git diff` is fine. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **No real Kubernetes, no cloud:** this phase is pure simulation and needs no cluster.
  - Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d`, `minikube` or `kubectx`.
  - Never read or modify `~/.kube/`, `$KUBECONFIG` or `~/.config/gcloud/`. The owner is logged into company accounts.
  - Any future real-cluster check is P8's. It uses an isolated kind cluster with a dedicated kubeconfig under the repo (`KUBECONFIG=$PWD/tmp/kind-failcraft.kubeconfig`), never `~/.kube`.
  - If a P2d step seems to need a cluster, stop and report BLOCKED.
- **Node:** every JS command runs with `PATH=/opt/homebrew/bin:$PATH` (Node 26). pnpm is `~/Library/pnpm/bin/pnpm`. Keep `pnpm-workspace.yaml` `allowBuilds: esbuild: false`. An RTK hook may rewrite plain `pnpm lint`, so use `make` targets or `rtk bypass pnpm lint`.
- **License / deps:** Apache-2.0. P2d adds no crates and no npm packages, and `Cargo.lock` must not change. Every cargo command takes `--locked` (as in P2b).
- **Formatting:** before reporting, run `cargo fmt -p failcraft-sim-flashsale -p failcraft-schema` (only the crates you touched) and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your JS/TS/JSON paths>`. Scope both to your own files (ruling P2a-22).
- **Determinism (spec §5, §8.4):**
  - Integer nanosecond time (`u64`), with no `f64` time.
  - No `HashMap`/`HashSet` iteration in engine logic.
  - No platform transcendental maths (use `libm`). HPA ratios are `f64` built only from `+ − × ÷` and `ceil` (IEEE-exact), never `powf`/`ln`.
  - Seeds are 16-char lowercase hex.
- **Common random numbers:** new randomness comes only from new per-box streams (`box/{id}/pods`, `box/{id}/nodes`, `box/{id}/chaos`, `box/{id}/mesh`, `box/{id}/gw`). Buyer draws (`buyer_schedule`) never change. A stream is drawn only when its box acts.
- **Goldens:** every existing file in `testdata/goldens/` (P2a's `flashsale-presets.json`, `toy-*.json`, and any P2b file that has landed) must still pass `cargo test --locked -p failcraft-registry --test golden` after every P2d task.
  - A golden changes only with a documented reason in the task report. P2d gives none for existing files: a design without a Kubernetes box must produce byte-identical `result_hash` and `output_hash`.
  - P2d adds `testdata/goldens/flashsale-k8s.json` (Task 12).
  - Ruling P2a-34 still holds: no engine-version bump for golden changes before release.
- **Metric IDs:** `name{label="value",...}`, labels sorted by key. Kubernetes metrics are registered in `init` **only when the topology has that box**. A gauge registered at 0 enters every bucket and changes `output_hash`.
- **Hot path:** no heap allocation or `format!` per event after `init` (P2a rule). Pod slots are reused through a free list. Events stay `Copy`.
- **No panics on input:** every invalid design gives `Err(String)` naming the box id; `build` never panics. Errors follow P2a's style: `"<box-id>: <field> must be …"`.
- **Inputs** use `#[serde(deny_unknown_fields)]`. Field-less enum variants are `{}` structs (ruling P2a-26). Outputs stay lenient, and new output fields are `#[serde(default, skip_serializing_if = …)]` so existing JSON is unchanged.
- **Kubernetes numbers** come from the research doc or from Kubernetes / KEDA / Envoy documentation, as quoted in K1–K15. A value with no source (endpoint propagation lag, preset sizes) is marked *illustrative* in hints and docs.

## Review Focus

These failure modes are the most likely to hurt a real user, and no feature test covers them naturally. Each one has a pinned test in the task that owns it.

1. **A pod that can never become ready.** Example: `app_init` longer than liveness `initial_delay + threshold × period` with no startup probe. Users expect CrashLoopBackOff delays of 10 s → 300 s, a run that finishes at `duration_ms`, and no event explosion. Test: Task 8 `crashloop_without_startup_probe_is_bounded`.
2. **Zero ready endpoints.** All pods are Pending, killed, crashlooping or terminating. Requests must fail fast with an `errors_total{code="no_endpoints"}` 503, buyers must all resolve and nothing may hang or panic. Test: Task 5 `no_ready_pods_fail_fast`.
3. **Hostile Kubernetes configs pasted from a share link.** Examples: `min_replicas > max_replicas`, a 10⁶-pod autoscaler, probe `timeout_ms > period_ms`, a deployment managing nothing, two autoscalers on one deployment, a chaos box targeting a role nobody plays. Each gives one clear error naming the box. An autoscaler without CPU requests is *not* an error: it is inert, as in Kubernetes. Test: Task 2 `rejects_invalid_k8s_designs`.
4. **Killing a pod mid-transaction or mid-payment.** Row locks are released, the transaction rolls back (`Abort{ConnectionReset}`), nothing oversells and nothing panics. An order whose pod died during payment stays `Pending` and is judged by P2a's cut-off rule. Test: Task 7 `pod_kill_mid_txn_rolls_back`.
5. **Retry multiplication** (client × gateway × mesh retries) with idempotency off. It must surface as duplicate orders in the §7.5 check, stay bounded by the configured counts and finish. Test: Task 10 `mesh_retries_duplicate_orders_without_idempotency`.

A sixth case, "a design without Kubernetes boxes is unchanged", is enforced by the golden gate in every task's verification step.

## Assumed landed API (P2a, re-checked 2026-11-30)

Each name below was read from the working tree on 2026-11-30.

**P2b caution:** P2b runs in the same Rust lane and edits `schema/src/flashsale/design.rs`, `validate.rs`, `model.rs`, `entities.rs` and `postgres.rs`. Every P2d task that edits one of those files starts with **Step 0: re-read the named functions in the current tree**:

- if P2b renamed or moved one, use the new name and record "Rulings needed: P2d-n …" in the report;
- never revert P2b edits;
- make additive, minimal hunks.

| Item | Landed shape |
|---|---|
| Model core | `FlashSale` in `sims/flashsale/model/src/model.rs`.<br>Slabs: `buyers`, `attempts`, `orders`, `replicas: Vec<Replica { checkout, threads: Servers, pool: Pool, inflight, requests }>`, `checkouts: Vec<Checkout { first_replica, rr, app, retry }>`, `lbs`, `gates: Vec<Gate>`, `db: Db`, `effects`, `truth`, `h: Option<Handles>`.<br>Flow: `send → route → thread_granted → connect → begin_txn → … → respond → client_result`. |
| Event | `#[derive(Clone, Copy)] enum Event` with 12 variants. `Traceable::trace_key` = `splitmix64(splitmix64((kind << 32) \| id) ^ second)`, with kinds 0–11. |
| Topology | `validate(&FlashSaleParams) -> Result<Topology, String>`.<br>`Topology { buyers, checkouts: Vec<CheckoutTopo{box_ix,cfg,store,payment}>, stores, payments, lbs: Vec<LbTopo{box_ix,algorithm,targets}>, front: Target, box_ids }`.<br>`Target::{Lb(usize), Replica{checkout,replica}}`.<br>Private `Kind`, `ROLE_TABLE`, `role_name`, and helpers `positive`, `prob`, `dist`, `retry`.<br>Caps: `MAX_POOL_TOTAL` 100 000, `MAX_REPLICAS_TOTAL` 100 000, `MAX_LB_CHAIN` 4, `MAX_ATTEMPTS_TOTAL` 20 000 000. |
| Resources | `Servers::{new, acquire, release, remove, busy, queued}`, `Gate::{new, try_open, open}`, `Pool::{new, acquire(who, &mut Gate) -> PoolGrant, release, remove}`. |
| DB | `Db::{begin_txn, resume, stmt_done, wait_timeout, store_gauges, sku_gauges}`. `program(&StockStrategy, TxnKind) -> &'static [Step]`. `TxnKind::{Purchase, Confirm, Restore}`. `arm_wait_timeout` (D6 of P2a). |
| Streams | `key = format!("box/{}/{what}", box_id)` in `init`; `ctx.stream(&key)`. |
| Metrics | `Handles::register(ctx, &Topology, &[Ident])` in `metrics.rs`. `ERROR_CODES` = `["40001","timeout","too_many_clients","unique_violation"]`. |
| Summary | `FlashSaleSummary { checks, witness_events, skus, latency }` via `truth::build_summary(SummaryInput)`. |
| Test helpers | `tests/common/mod.rs`: `try_build`, `run -> Run{engine,summary,counters,buckets}`, `tiny(strategy, iso)` (boxes `[buyers, checkout, pg]`), `scenario(count, stock, window_ms)`, `request(d, s, seed, duration_ms)`, `set(v, ptr, x)`, `with_pay`, `preset(stem)`, `scenario_file(stem)`, `summary(&Run)`. |
| UI package | `@failcraft/sim-flashsale-ui`: `CATALOGUE`, `BOX_HINTS`, `ROLE_TABLE`, `ROLE_LABEL`, `canConnect`, `validateDesign`, `PRESETS: Preset{id,name,story,design}`, `SCENARIOS`, `presetRequest(id, scenario = DEFAULT_SCENARIO)`, `boxDefaults(kind)` (reads preset 04), `newBox`, `nodeLines`, `metricIdsFor`, `parseSummary`. Tests: `validation-vectors.json` (13 cases, run against Rust in `conformance.test.ts`), `hints.test.ts` (every schema field has a hint). |
| Web | `components/workspace/canvas/flow-model.ts` (`toNodes`, `toEdges`, `connectEndNotice`), `smart-box-node.tsx`, `lib/content/presets.ts` (`PRESETS`, `PRESET_IDS`, used by story frontmatter `presets:`), `e2e/scenarios.spec.ts` (expects 10 presets). |
| Go CLI | `cli/internal/flashsale/design.go` `ListPresets` requires preset file names `NN-slug.json` and labels unknown kinds "simulation only". `design_test.go` asserts `len(ps) == 4`. |

**Assumed P2b API** (from the P2b plan `2026-11-30-failcraft-p2b-flashsale-stores-async.md`, not yet landed; every task's Step 0 re-checks it):

- **Schema (P2b Task 1):**
  - `BoxConfig` gains `QueueStream(QueueStreamConfig { broker: Broker::Kafka { partitions, .. } | … })` and `Worker(WorkerConfig { replicas, concurrency, pool_size, process_time, … })`;
  - `Role` gains `QueueConsumer` (`worker → queue`) and others;
  - `Scenario.faults: Vec<Fault>` with `Fault { at_ms, target: Role, kind: FaultKind }`. Hence P2d's `ChaosFault` / `ChaosTarget` names.
- **Events:** P2b takes `trace_key` kinds 12–29 (its D24). P2d's `K8sEvent` uses 100+, so there is no clash.
- **Metrics:** `consumer_lag{box=<queue>}` (Kafka: Σ end − committed). KEDA (Task 11) reads the same quantity from the model, not from the gauge.
- **UI defaults:** `testdata/flashsale/box-defaults.json` (P2b Task 3) becomes the single source of `boxDefaults`. P2d Task 13 adds its seven kinds there when the file exists.
- **Roles test:** P2b's "each (from, to) kind pair has at most one role" holds for P2d's rows (every pair is unique).

## Decisions this plan fixes (K1–K19)

**K1. Box kinds and roles.** The new `BoxConfig` kinds (each tag equals its box-docs file name) are `cluster`, `deployment`, `autoscaler`, `health_probes`, `gateway`, `service_mesh` and `chaos`. The new link roles are `manages`, `scales`, `probes` and `sidecar`.

Role-table rows:

| From | Role | To |
|---|---|---|
| deployment | manages | checkout |
| autoscaler | scales | deployment |
| health_probes | probes | deployment |
| service_mesh | sidecar | deployment |
| buyers | http | gateway |
| load_balancer | http | gateway |
| gateway | http | load_balancer |
| gateway | http | checkout |

Placement rules:

- **Cluster:** at most one. It has no links, and every deployment runs on it. Without a cluster box, pods schedule on an implicit cluster of unlimited capacity.
- **Chaos:** has no links. It targets a role (K12).
- **Gateway:** counts as one hop toward `MAX_LB_CHAIN` (4).

**K2. Pods.**

- **Slots:** a pod is a `Replica` slot with pod state in `K8sState.pods[slot]`. Free slots are reused, lowest first.
- **Phases and gauge codes** (`pod_phase` gauge in brackets):
  - `None` (0)
  - `Pending` (1, unschedulable)
  - `Starting` (2: scheduling, image pull or app init)
  - `NotReady` (3: running, readiness not yet passed or failed)
  - `Ready` (4)
  - `Terminating` (5)
  - `Backoff` (6: CrashLoopBackOff wait)
- **Initial pods:** a managed checkout's initial desired count is `clamp(checkout.replicas, autoscaler.min, autoscaler.max)` when an autoscaler scales it, else `checkout.replicas`. Those pods start **Ready at t = 0** (a pre-warmed service before the sale) and bind to nodes first-fit. Pods that do not fit are `Pending`.
- **Pod generation:** each pod has `gen: u32`, bumped on restart, kill and delete. Every pod event carries `gen`, and a stale one does nothing.
- **Pod deletion order** (HPA scale-down, rollout, ReplicaSet surplus), following Kubernetes' ActivePods ranking:
  1. Pending before others;
  2. then not-Ready before Ready;
  3. then the most recently created (highest creation sequence) first.

**K3. Scheduling and node autoscaling.**

- A pod requests `cpu_request_millis` (0 when `None`) and `memory_request_mib`.
- **Binding:** first-fit by node index on free allocatable (`node_cpu_millis`, `node_memory_mib`).
- **Pending:** a pod that fits nowhere is `Pending`, and every pod deletion or new node re-runs binding over Pending pods in creation order.
- **Node autoscaler** (`karpenter` or `cluster_autoscaler`; identical behaviour, different research defaults: Karpenter ~45–90 s, Cluster Autoscaler 3–5 min). When a pod becomes Pending:
  - `needed = ceil(pending cpu / node_cpu)` (and likewise for memory; take the larger), minus nodes already provisioning;
  - cap `needed` so that `nodes + provisioning ≤ max_nodes`;
  - each new node is ready at `now + provision_time` (stream `box/{cluster}/nodes`, one draw per node).
- No node scale-down (ponytail: `// ponytail: nodes never scale down; add consolidation if a scenario needs it`).

**K4. Startup phases.**

- **New pod:** `Starting` = `scheduling` → `image_pull` → `app_init`. All three are drawn at creation from `box/{dep}/pods`, in that order, always (so the draw count is fixed).
- **Image cache:** the pull is skipped (0 ns) when the pod's node already pulled this deployment's current revision. The implicit cluster has no cache.
- **Initial pods** mark their nodes cached for revision 0.
- **Container restart:** `Backoff` → `app_init` only (redrawn).
- **After `app_init`:**
  - with a readiness probe enabled, the pod is `NotReady` until its first success;
  - otherwise it is `Ready` at once.
- **Startup probe** (K10) gates liveness and readiness.

**K5. CPU.**

- **No limit:** `cpu_limit_millis: None` means there is no CPU queue, and an app segment works exactly as in P2a (a delay while holding the thread).
- **With a limit `L`:** the pod has `cores = ceil(L/1000)` FIFO CPU slots (a `Servers`). An app segment queues for a slot and runs for `ceil(app_ns × cores × 1000 / L)` ns.
  - `// ponytail: FIFO cores approximate CFS quota; a fair-share CPU model if throttling detail matters`.
- **Accounting:** CPU time is the **unscaled** `app_ns`, added to `pod.app_cpu_ns` when the segment completes. Sidecar CPU (K13) goes to `pod.sidecar_cpu_ns`.

**K6. Endpoints and routing.**

- Each managed checkout keeps `endpoints: Vec<u32>` (pod slots in creation order) plus an `rr` cursor.
- **Joining:** a pod joins when it becomes `Ready`.
- **Leaving:** a pod leaves `endpoint_lag_ms` after it stops being Ready or starts Terminating (event `EndpointRemove{pod,gen}`). A pod killed abruptly leaves at once.
- **Routing:** `Target::Pods{checkout}` replaces the flattened `Target::Replica` entries for a managed checkout.
  - An LB picks among endpoints with its own algorithm (rr cursor per checkout, least-conn by pod `inflight`, p2c from the LB's stream).
  - A checkout front uses round robin.
  - An empty endpoint list makes the request fail immediately: `Outcome::Error`, counter `errors_total{box=<checkout>,code="no_endpoints"}`.
- **Accepting:** a pod in the endpoint list that has stopped accepting (K7) answers new requests with `code="reset"`.

**K7. Termination and kills.**

- **Graceful delete** (scale-down, rollout, surplus):
  1. at `t0` the pod is `Terminating`, with `EndpointRemove` at `t0 + endpoint_lag_ms`;
  2. it keeps accepting until `t0 + pre_stop_ms` (the preStop sleep);
  3. it then refuses new requests (`reset`) but finishes in-flight work;
  4. at `t0 + grace_ms` (default 30 000, the Kubernetes `terminationGracePeriodSeconds`) whatever is left is killed.
- **Kill** (grace expiry, chaos `pod_kill`, liveness restart): every attempt with `replica == slot && !server_done`, in-flight or queued, gets these, in attempt-id order:
  1. the client receives `Outcome::Error` with `code="reset"`;
  2. LB `inflight` is decremented along `lb_path`;
  3. an open transaction is aborted through `Db::kill_txn` (rollback, locks released, `Abort{ConnectionReset}` emitted);
  4. an attempt in the payment phase is marked `killed`. Later events for it do nothing, and its order stays `Pending`.

  The pod's pool connections close (`Gate::close(n)`), its threads, pool and CPU slots are reset, and `inflight` drops to 0.
  `// ponytail: kill scans the attempts slab (O(attempts) per kill); a per-pod intrusive list if kills get frequent`.
- **Endpoint lag** is a deployment field (no cluster required). It is *illustrative*: no source gives a number.

**K8. Rolling update** (Kubernetes deployment controller, simplified; values from the research doc).

- **Trigger:** `RollingUpdate { at_ms, max_surge_pct, max_unavailable_pct, set_replicas }` at `at_ms`. It bumps the revision, and if `set_replicas` is `Some(n)` it sets desired = `n` (applying a manifest that carries `replicas`; this is the Zalando "new ReplicaSet smaller than the HPA-scaled old one").
- **Bounds:**
  - `surge = ceil(D × max_surge_pct / 100)`;
  - `unavail = floor(D × max_unavailable_pct / 100)`;
  - if both are 0, `unavail = 1`;
  - `max_total = D + surge`, `min_avail = D − unavail`.
- **`reconcile` steps:** it runs at the trigger and on every pod Ready/NotReady/delete of the deployment while the rollout is active. Terminating pods count in nothing.
  1. Create new-revision pods: `n = min(max_total − (old + new), D − new)` when positive.
  2. `max_down = (old + new) − min_avail − (new − new_ready)`. Delete old pods, not-Ready first (K2 order), up to `max_down`. Ready old pods are capped so that `old_ready + new_ready − removed ≥ min_avail`.
  3. Done when `new_ready == D && old == 0`. Record `rollout_done_ns`.
- **HPA during a rollout** changes D, and the next `reconcile` uses it.
- **Worked example** (D = 4, 25/25, 5 s pod startup, rollout at 10 s): ready never drops below 3, never more than 5 pods are counted, and the rollout is done at 30 s.

**K9. HPA** (Kubernetes HPA docs and the research doc; constants fixed, not settings).

- **Timing:**
  - **Scrape:** at every multiple of 15 s. It sets each Ready pod's utilisation over `[t − 15 s, t)`:
    - `Resource` = `(app + sidecar cpu_ns) / (15 s × (req_app + req_sidecar)/1000)`;
    - `ContainerResource` = app only.
    - A pod Ready for less than the whole window has a **missing** metric.
  - **Sync:** at every multiple of 15 s, just after the scrape at the same instant (it was scheduled earlier, K16).
- **Inert:** no CPU request on the deployment means no metric. The HPA records no decision (`hpa_inert` = 1 gauge) and never scales.
- **Recommendation** (replica_calculator; `tol = 0.1`). Ready pods with metrics are `M`, unready (any non-Ready, non-Terminating state) are `U`, missing are `X`, and Terminating pods are ignored.

```
ratio = (Σ_M usage / Σ_M request) / target
if U.empty && X.empty: return |ratio−1| ≤ tol ? current : ceil(ratio × |M|)
X pods := (ratio < 1) ? target utilisation (100% of desired) : 0
U pods := (ratio > 1) ? 0 : excluded
new = recomputed ratio over M ∪ X ∪ (U if included)
if |new−1| ≤ tol or (ratio<1 && new>1) or (ratio>1 && new<1): return current
r = ceil(new × count); if (new<1 && r>current) or (new>1 && r<current): return current
return r
```

  (`current` = desired replicas; with no `M` at all the sync keeps `current`.)
- **Normalisation:**
  1. Scale-up stabilisation window 0.
  2. Scale-down: desired = max of the recommendations with timestamp strictly after `now − scale_down_window_ms` (default 300 000) plus this one.
  3. Scale-up limit = `max(2 × current, current + 4)` per 15 s period (Percent 100 / Pods 4, selectPolicy Max).
  4. Scale-down limit 100% per 15 s.
  5. Clamp to `[min, max]`.
- **Recording:** a change records a `ScaleEvent` and sets desired; the ReplicaSet (or the rollout) creates or deletes pods.

**K10. Probes** (defaults from Kubernetes docs, quoted in research: period 10 s, timeout 1 s, failure threshold 3).

- **Schedule:** a probe runs at container start + `initial_delay_ms`, then every `period_ms`, one at a time per probe type. *Container start* is the instant `app_init` begins (after scheduling and pull, or after `Backoff`). Pre-warmed initial pods start at t = 0.
- **Startup gating of Ready:** with a startup probe enabled, the pod cannot be Ready (and readiness does not run) before the startup probe's first success. Without a readiness probe it becomes Ready at that success.
- **Execution:** a probe is an `Attempt` with `buyer = PROBE` (`u32::MAX`), `probe = (slot, kind)` and `phase = TxnKind::Probe`.
  - **`process`:** fails immediately if the container is not listening (`Starting`/`Backoff`). Otherwise it queues FIFO for a pod thread and succeeds when granted, holding the thread for 0 ns.
  - **`database`:** thread → pod pool connection → one `SELECT 1` statement (program `PROBE`: one plain read, no lock, no commit) on the checkout's stock store, with chaos stock_store faults applied → release.
  - **Timeout:** a probe not done by start + `timeout_ms` fails; it is removed from the thread or pool queue (`Servers::remove`/`Pool::remove`), and a DB statement already in service finishes and is ignored.
- **Guards:** every function that indexes `buyers[attempt.buyer]` skips probes (idempotency, `client_result`, `next_try`, `truth.emit`, `requests_total`, `unresolved_attempts`).
- **Liveness:** `failure_threshold` consecutive failures → container restart (K11). Readiness keeps probing.
- **Readiness:** one success → `Ready` (endpoints join); `failure_threshold` consecutive failures → `NotReady` (endpoints leave after the lag). It never restarts.
- **Startup:** while it is enabled and has not yet succeeded, liveness and readiness do not run. `failure_threshold` failures → restart. One success → liveness and readiness start.
- **Same-instant ordering:** the `app_init` completion event was scheduled at container start, earlier than a probe tick at the same instant, so it fires first (the probe sees "listening").

**K11. CrashLoopBackOff.**

- Restart `n` (1-based since the last reset) waits `min(10 s × 2^(n−1), 300 s)` in `Backoff`, then `app_init`.
- The counter resets after the container has run 600 s without a restart.
- Each restart increments `restarts_total{box=<dep>}` and records a `restarted` pod event.

**K12. Chaos** (spec §7.3: pod kill, network latency/loss/reset, partitions; §7.7: faults target roles).

- **Shape:** `ChaosConfig { target: ChaosTarget, at_ms, fault: ChaosFault }`, one experiment per chaos box. `ChaosTarget` is `checkout | stock_store | payment_provider`, and each value hits every box in that role.
- **Network faults** are active in `[at_ms, at_ms + duration_ms)`. They apply per traversal of the link into the target:
  - **`checkout`:** every request handed to a pod (after routing, before the sidecar or thread queue);
  - **`stock_store`:** every statement submit, the probe `SELECT 1` included;
  - **`payment_provider`:** every payment call.
- **Effects by fault:**

  | Fault | `checkout` | `stock_store` | `payment_provider` |
  |---|---|---|---|
  | `latency{add}` | delay +`add` (a sample per traversal) | delay +`add` | delay +`add` |
  | `loss{prob}` | request vanishes (the client times out) | statement never arrives (`arm_wait_timeout` → `Abort{Timeout}`) | call never arrives (`PaymentDeadline`, no `LateCapture`) |
  | `reset{prob}` | `Outcome::Error code="reset"` | `Abort{ConnectionReset}` | call fails → Restore |
  | `partition{}` | `loss` with prob 1 (no draw) | `loss` with prob 1 | `loss` with prob 1 |

  Draws come from `box/{chaos}/chaos`, only while active and only for affected traversals. Several active faults on one target apply in chaos-box design order.
- **`pod_kill{count}`:** at `at_ms`, kill `count` pods (K7 kill) picked uniformly among Ready pods of every deployment managing a target checkout (`next_u64 % n`, repeated without replacement). The ReplicaSet then creates replacements.

**K13. Service mesh** (Envoy docs defaults, noted in hints as "Envoy default": outlier `consecutive_5xx` 5, `base_ejection_time` 30 s, `max_ejection_percent` 10 with at least one host ejectable; retry budget 20% with `min_retry_concurrency` 3).

- **Inbound path into a pod of a meshed deployment:**
  1. **Sidecar gate:** at most `max_concurrency` active; up to `max_pending` wait FIFO; anything beyond is rejected with `Outcome::Error code="overflow"` (a 503).
  2. **Sidecar CPU:** `cpu_per_request` (stream `box/{mesh}/mesh`) on `ceil(cpu_limit_millis/1000)` FIFO sidecar cores, using the K5 scaling.
  3. The P2a thread queue.

  The gate slot is held until the response.
- **Outlier ejection:** `consecutive_5xx` consecutive `Outcome::Error` responses from one pod eject it from the mesh's routing for `base_ejection_ms × times_ejected`. At most `max(1, floor(max_ejection_pct × endpoints / 100))` pods are ejected at once.
- **Retries** follow K14, with budget: a retry is allowed only if `active_retries < max(3, retry_budget_pct × active_requests / 100)`.

**K14. Hop retries (gateway and mesh).**

- **Retryable:** `Outcome::Error` (any code) and a per-try timeout. `sold_out`, `limit_exceeded`, `payment_failed` and `ok` are final.
- **On a retryable result** at a retrying hop with retries left (and budget, for the mesh), the result is not passed up. After `backoff_ns(hop.backoff, n)` (stream `box/{id}/gw` or `box/{id}/mesh`), a **child attempt** is created:
  - same buyer and idempotency key;
  - `sent_ns` = the parent's `sent_ns`;
  - its own `ClientTimeout` at the parent's original deadline;
  - routed again from that hop (gateway: next target; mesh: re-pick an endpoint);
  - `buyer.primary` = child.

  The parent becomes `superseded`: its server-side effects stand, and its late result is dropped.
- **Per-try timeout:** if `per_try_timeout_ms > 0` and the try has no result after that time, a child spawns immediately and the parent keeps running server-side. This is how retries create duplicate orders when idempotency is off.
- **Gateway `timeout_ms`:** the total time from the first try at the gateway. When it passes, the client gets `Outcome::Error code="gateway_timeout"` and every live try is superseded.
- **Stacking:** each hop retries on its own (gateway retries × mesh retries × client retries), which is the Uber amplification.

**K15. KEDA on queue lag** (KEDA docs and research: Kafka `lagThreshold` 10, `pollingInterval` 30 s, `cooldownPeriod` 300 s, `activationLagThreshold` 0, `minReplicaCount` 0, replicas capped at the partition count unless `allowIdleConsumers`).

- **Activation:** every `polling_interval_ms`, if `lag > activation_lag_threshold` and replicas = 0 → desired 1. If `lag == 0` for `cooldown_ms` → desired = 0 (when `min_replicas == 0`).
- **Scaling:** at replicas ≥ 1, the K9 sync runs every 15 s with the external metric `AverageValue` target = `lag_threshold`, so `ratio = (lag / replicas) / lag_threshold`. All pods count as `M` (an external metric has no unready handling).
- **Cap:** `min(max_replicas, partitions)` unless `allow_idle_consumers`.

**K16. Event ordering and init.**

- `init` runs P2a's steps unchanged, then (only when `topo.k8s` is non-empty) in this order:
  1. nodes;
  2. initial pods (Ready at 0, with endpoints in creation order);
  3. chaos start events (design order);
  4. probe ticks (pod order, then liveness / readiness / startup);
  5. the scrape timer (first fire 15 s);
  6. the HPA timers (first sync 15 s, autoscalers in design order);
  7. the KEDA poll timers;
  8. the rollout triggers.
- Each periodic handler schedules its next fire first, so the same-instant order stays stable.
- New events go in `Event::K8s(K8sEvent)` with `trace_key` kinds 100+ (pod/box id, gen). P2a's kinds 0–11 are untouched.

**K17. Metric IDs** (registered only for boxes present):

| Metric | IDs |
|---|---|
| Gauges | `pods{box=<dep>,state=<pending\|starting\|ready\|terminating>}` ("starting" covers Starting, NotReady and Backoff)<br>`pods_desired{box=<dep>}`<br>`pod_phase{box=<dep>,pod="<slot>"}` (K2 codes)<br>`pod_cpu_pct{box=<dep>,pod="<slot>"}` (last scrape, Resource basis, 0 without request)<br>`nodes{box=<cluster>,state=<ready\|provisioning>}`<br>`hpa_desired{box=<autoscaler>}`<br>`hpa_metric_pct{box=<autoscaler>}` (the K9 `ratio × target`, or the lag per replica for KEDA)<br>`hpa_inert{box=<autoscaler>}`<br>`chaos_active{box=<chaos>}` |
| Counters | `restarts_total{box=<dep>}`<br>`errors_total{box=<checkout>,code=<no_endpoints\|reset\|overflow\|gateway_timeout>}` (`ERROR_CODES` extended; counters appear only when recorded, so registering them for every checkout is output-neutral)<br>`mesh_retries_total{box=<mesh>}`, `mesh_overflow_total{box=<mesh>}`, `mesh_ejections_total{box=<mesh>}`<br>`gateway_retries_total{box=<gw>}` |

Pod slots per deployment are registered for `0..max_pods(dep)`, where `max_pods = max(replicas, autoscaler.max, set_replicas) + surge` (cap 256).

**K18. Summary.** `FlashSaleSummary.k8s: Option<K8sSummary>` holds:

- `deployments: Vec<DeploymentOutcome { id, pods_created, restarts, min_ready, max_ready, final_ready, rollout_done_ns: Option<u64>, min_ready_during_rollout: Option<u32> }>`;
- `scale_events: Vec<ScaleEvent { t_ns, box, from, to }>` (cap 1 000);
- `pod_events: Vec<PodEvent { t_ns, box, pod, kind }>` (cap 10 000), where `kind` is one of `created | ready | not_ready | restarted | killed | terminating | deleted`.

It is `None` (and so absent from the JSON) without Kubernetes boxes.

**K19. Bounds.**

- **Pods:** `max_pods(dep) ≤ 256`; Σ max_pods + static replicas ≤ `MAX_REPLICAS_TOTAL`; `max_pods × pool_size` counts toward `MAX_POOL_TOTAL`.
- **Probes:** `build` (which knows `opts.end`) checks that the attempt bound fits `MAX_ATTEMPTS_TOTAL`:

```
probe_bound = Σ_dep max_pods × Σ_enabled_probe ceil(end_ms / period_ms)
child_bound = buyers × (client attempts + 1) × (gateway retries + 1) × (mesh retries + 1)
```

  If it does not fit, the error is `"design: probes and retries exceed the attempt budget"`.
- **Hop retries:** `retries ≤ 10`. **Nodes:** `max_nodes ≤ 1 000`.

---

## File Structure

| Path | Responsibility | Tasks |
|---|---|---|
| `schema/src/flashsale/k8s.rs` (new) | All new input types (K1, K12, K13) | 1 |
| `schema/src/flashsale/design.rs` | `BoxConfig` +7 variants, `Role` +4 variants (append only) | 1 |
| `schema/src/flashsale/output.rs` | `AbortReason::ConnectionReset`; `K8sSummary` family; `FlashSaleSummary.k8s` | 1 |
| `schema/src/flashsale/mod.rs`, `schema/src/lib.rs` | `mod k8s;` + re-exports; schema tests | 1 |
| `schema/generated/*.json`, `packages/schema-ts/src/{generated,index}.ts` | Regenerated / re-exported | 1 |
| `sims/flashsale/model/src/k8s/mod.rs` (new) | `K8sState`, `K8sEvent` (+ trace parts), `K8sHandles`, dispatch `handle_k8s`, init | 5 |
| `sims/flashsale/model/src/k8s/topo.rs` (new) | K8s graph/value validation, `K8sTopo` | 2 |
| `sims/flashsale/model/src/k8s/hpa.rs` (new) | Pure K9 maths | 3 |
| `sims/flashsale/model/src/k8s/rollout.rs` (new) | Pure K8 `reconcile` | 4 |
| `sims/flashsale/model/src/k8s/cluster.rs` (new) | Pure K3 binder + node autoscaler; K11 `backoff_delay_ns` | 4 |
| `sims/flashsale/model/src/k8s/pods.rs` (new) | Pod lifecycle, endpoints, CPU, termination, kill (K2–K7) | 5, 6 |
| `sims/flashsale/model/src/k8s/chaos.rs` (new) | K12 fault engine | 7 |
| `sims/flashsale/model/src/k8s/probes.rs` (new) | K10/K11 wiring | 8 |
| `sims/flashsale/model/src/k8s/autoscale.rs` (new) | Scrape + HPA wiring (K9); KEDA wiring (K15) | 9, 11 |
| `sims/flashsale/model/src/k8s/mesh.rs` (new) | Sidecar, outlier, hop retries, gateway (K13, K14) | 10 |
| `sims/flashsale/model/src/k8s/keda.rs` (new) | Pure K15 maths | 11 |
| `sims/flashsale/model/src/{lib,validate,model,entities,postgres,metrics,truth,resources}.rs` | Thin additive hooks only (each task lists its hunks) | 2, 5–10 |
| `sims/flashsale/model/tests/k8s_*.rs` (new) | One integration test binary per task | 2, 5–12 |
| `sims/flashsale/model/tests/common/mod.rs` | K8s builders (added where first needed) | 5–10 |
| `testdata/flashsale/presets/1[1-7]-k8s-*.json`, `testdata/flashsale/scenarios/k8s-*.json` (new) | Presets and scenarios | 12 |
| `testdata/goldens/flashsale-k8s.json` (new) | 7 golden cases | 12 |
| `sims/flashsale/ui/src/*` + tests | Catalogue, hints, roles, validate mirror, presets, node lines, group helpers | 13 |
| `apps/web/components/workspace/canvas/*` + tests | Deployment group rendering, connect resolution | 14 |
| `apps/web/lib/content/presets.ts`, `apps/web/e2e/scenarios.spec.ts`, `apps/web/test/presets.test.ts` | 7 new presets | 15 |
| `sims/flashsale/content/{boxes,stories}/*.mdx` | Settings with exact field names; story presets/scenario + "Reproduce" | 15 |
| `cli/internal/flashsale/design_test.go` | Preset-count assertion made robust | 12 |
| `sims/flashsale/model/tests/perf.rs`, `CONTRIBUTING.md` | K8s perf smoke, repo map | 16 |

---

### Task 1: Schema types, roles, summary, JSON Schema and TypeScript

**Files:**
- Create: `schema/src/flashsale/k8s.rs`
- Modify:
  - `schema/src/flashsale/design.rs`: append the variants to `BoxConfig` and `Role`;
  - `schema/src/flashsale/output.rs`;
  - `schema/src/flashsale/mod.rs`: `mod k8s;`, re-exports, tests;
  - `schema/src/lib.rs`: re-exports;
  - `packages/schema-ts/src/index.ts`.
- Regenerate: `schema/generated/flashsale-params.schema.json`, `schema/generated/flashsale-summary.schema.json`, `packages/schema-ts/src/generated.ts`.

**Interfaces:**
- Consumes: `Dist`, `Backoff`, `BoxId`, `Ident` (landed).
- Produces (every input struct is `#[serde(deny_unknown_fields)]`; every enum derives `Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq`, and the field-less ones also `Copy, Eq`):

```rust
// design.rs (append)
BoxConfig::{Cluster(ClusterConfig), Deployment(DeploymentConfig), Autoscaler(AutoscalerConfig),
            HealthProbes(HealthProbesConfig), Gateway(GatewayConfig), ServiceMesh(ServiceMeshConfig),
            Chaos(ChaosConfig)}
Role::{Manages, Scales, Probes, Sidecar}
// k8s.rs
pub struct ClusterConfig { pub nodes: u32, pub node_cpu_millis: u32, pub node_memory_mib: u32, pub node_autoscaler: NodeAutoscaler }
#[serde(tag="kind")] pub enum NodeAutoscaler { None {}, Karpenter { max_nodes: u32, provision_time: Dist }, ClusterAutoscaler { max_nodes: u32, provision_time: Dist } }
pub struct DeploymentConfig { #[serde(default)] pub cpu_request_millis: Option<u32>, #[serde(default)] pub cpu_limit_millis: Option<u32>,
    pub memory_request_mib: u32, pub startup: PodStartup, pub termination: Termination, pub rollout: Rollout }
pub struct PodStartup { pub scheduling: Dist, pub image_pull: Dist, pub app_init: Dist }
pub struct Termination { pub pre_stop_ms: u32, pub grace_ms: u32, pub endpoint_lag_ms: u32 }
#[serde(tag="kind")] pub enum Rollout { None {}, RollingUpdate { at_ms: u32, max_surge_pct: u32, max_unavailable_pct: u32, #[serde(default)] set_replicas: Option<u32> } }
pub struct AutoscalerConfig { pub min_replicas: u32, pub max_replicas: u32, pub metric: ScaleMetric, pub scale_down_window_ms: u32 }
#[serde(tag="kind")] pub enum ScaleMetric { Cpu { target_pct: u32, source: CpuSource },
    QueueLag { lag_threshold: u32, activation_lag_threshold: u32, allow_idle_consumers: bool, polling_interval_ms: u32, cooldown_ms: u32 } }
pub enum CpuSource { Resource, ContainerResource }            // snake_case strings
pub struct HealthProbesConfig { pub liveness: Probe, pub readiness: Probe, pub startup: Probe }
pub struct Probe { pub enabled: bool, pub check: ProbeCheck, pub initial_delay_ms: u32, pub period_ms: u32, pub timeout_ms: u32, pub failure_threshold: u32 }
pub enum ProbeCheck { Process, Database }                      // snake_case strings
pub struct HopRetry { pub retries: u32, pub per_try_timeout_ms: u32, pub backoff: Backoff }
pub struct GatewayConfig { pub timeout_ms: u32, pub retry: HopRetry }
pub struct ServiceMeshConfig { pub retry: HopRetry, pub retry_budget_pct: u32, pub outlier: OutlierEjection, pub sidecar: Sidecar }
pub struct OutlierEjection { pub enabled: bool, pub consecutive_5xx: u32, pub base_ejection_ms: u32, pub max_ejection_pct: u32 }
pub struct Sidecar { pub max_concurrency: u32, pub max_pending: u32, pub cpu_request_millis: u32, pub cpu_limit_millis: u32, pub cpu_per_request: Dist }
pub struct ChaosConfig { pub target: ChaosTarget, pub at_ms: u32, pub fault: ChaosFault }
pub enum ChaosTarget { Checkout, StockStore, PaymentProvider }  // snake_case strings
#[serde(tag="kind")] pub enum ChaosFault { PodKill { count: u32 }, Latency { duration_ms: u32, add: Dist },
    Loss { duration_ms: u32, prob: f64 }, Reset { duration_ms: u32, prob: f64 }, Partition { duration_ms: u32 } }
// output.rs
AbortReason::ConnectionReset
FlashSaleSummary { …, #[serde(default, skip_serializing_if = "Option::is_none")] pub k8s: Option<K8sSummary> }
pub struct K8sSummary { pub deployments: Vec<DeploymentOutcome>, pub scale_events: Vec<ScaleEvent>, pub pod_events: Vec<PodEvent> }
pub struct DeploymentOutcome { pub id: BoxId, pub pods_created: u64, pub restarts: u64, pub min_ready: u32, pub max_ready: u32,
    pub final_ready: u32, pub rollout_done_ns: Option<u64>, pub min_ready_during_rollout: Option<u32> }
pub struct ScaleEvent { pub t_ns: u64, #[serde(rename="box")] pub box_id: BoxId, pub from: u32, pub to: u32 }
pub struct PodEvent { pub t_ns: u64, #[serde(rename="box")] pub box_id: BoxId, pub pod: u32, pub kind: PodEventKind }
pub enum PodEventKind { Created, Ready, NotReady, Restarted, Killed, Terminating, Deleted }   // snake_case strings
```

- [ ] **Step 1: Write the failing tests** in `schema/src/flashsale/mod.rs`'s test module.
  - A `K8S_SHAPE` const: `PRESET_SHAPE`'s design plus one box of each new kind, using every variant at least once across a second const `K8S_VARIANTS`, and links `dep→checkout manages`, `hpa→dep scales`, `probes→dep probes`, `mesh→dep sidecar`, `buyers→gw http`, `gw→lb http`.

```rust
#[test] fn k8s_params_round_trip_exactly() {
    let p: FlashSaleParams = serde_json::from_str(K8S_SHAPE).unwrap();
    let v: serde_json::Value = serde_json::from_str(K8S_SHAPE).unwrap();
    assert_eq!(serde_json::to_value(&p).unwrap(), v);
    assert!(p.design.boxes.iter().any(|b| matches!(b.config, BoxConfig::Chaos(ChaosConfig { fault: ChaosFault::Partition { duration_ms: 1000 }, .. }))));
}
#[test] fn k8s_unknown_fields_rejected_everywhere() {
    // every object pointer inside the new boxes, incl. each ChaosFault / Rollout / NodeAutoscaler / ScaleMetric variant
    // swapped in via K8S_VARIANTS; same loop body as unknown_fields_rejected_everywhere; assert error contains "bogus"
}
#[test] fn summary_without_k8s_serializes_unchanged() {
    let s: FlashSaleSummary = serde_json::from_value(json!({"checks":[],"witness_events":[],"skus":[],
        "latency":{"count":0,"p50_ns":0,"p95_ns":0,"p99_ns":0,"max_ns":0}})).unwrap();
    assert!(s.k8s.is_none()); assert!(serde_json::to_value(&s).unwrap().get("k8s").is_none());
}
#[test] fn pod_event_shape() {
    let e = PodEvent { t_ns: 5, box_id: Ident::try_from("dep").unwrap(), pod: 2, kind: PodEventKind::NotReady };
    assert_eq!(serde_json::to_value(&e).unwrap(), json!({"t_ns":5,"box":"dep","pod":2,"kind":"not_ready"}));
    assert_eq!(serde_json::to_value(AbortReason::ConnectionReset).unwrap(), json!("connection_reset"));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-schema`. Expected: FAIL (the types do not exist).
- [ ] **Step 3: Implement** the types as listed. `Option<u32>` fields serialize `null` when `None` (no `skip_serializing_if`, so the round trip is exact).
- [ ] **Step 4: Regenerate and verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH make schema`.
  - Add every new type that `generated.ts` emits to `packages/schema-ts/src/index.ts` (P2a-23 rule; report any that are not emitted).
  - Run `cargo test --locked -p failcraft-schema && PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: PASS.
  - Run `cargo test --locked -p failcraft-registry --test golden`. Expected: PASS (existing goldens unchanged).
  - **Downstream compile:** `failcraft-sim-flashsale` matches `BoxConfig` exhaustively in `validate.rs` (`Kind::of`, the value-check loop, the topology loop). Keep it compiling with a stub that Task 2 replaces:
    - add the 7 `Kind` variants and their `name()`s;
    - right after the duplicate-id check, `validate` returns `Err("<id>: kind <kind> is not supported yet")` for the first box of a new kind;
    - the other two matches get a do-nothing arm for the new variants.
  - Run `cargo test --locked -p failcraft-sim-flashsale`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Validation, role table, `K8sTopo` and the TS-mirror vectors' Rust side

**Files:**
- Create: `sims/flashsale/model/src/k8s/mod.rs` (only `pub(crate) mod topo;` for now), `sims/flashsale/model/src/k8s/topo.rs`, `sims/flashsale/model/tests/k8s_validate.rs`
- Modify:
  - `sims/flashsale/model/src/lib.rs`: `mod k8s;`;
  - `sims/flashsale/model/src/validate.rs` (Step 0: re-read):
    - `Kind` +7 variants and `pub(crate)`;
    - `ROLE_TABLE` +8 rows (K1);
    - `role_name` +4;
    - `lb_depths` counts `Kind::Gateway` like `LoadBalancer`;
    - remove Task 1's stub arm;
    - one call `k8s::topo::check(&boxes, &kinds, &links, &out)` after the P2a graph rules and before the P2a value rules;
    - `Topology.k8s: K8sTopo`;
    - `Target::{Pods { checkout: usize }, Gateway(usize)}`, with LB/front targets for a managed checkout becoming `[Target::Pods{checkout}]`;
    - the replica and pool caps use `max_pods` for managed checkouts (K19).

**Interfaces:**
- Consumes: Task 1 types; landed `positive`, `prob`, `dist`, `retry` helpers (make them `pub(crate)`).
- Produces:

```rust
pub struct K8sTopo {                                   // all Vec in design order; empty = no k8s
    pub cluster: Option<(usize, ClusterConfig)>,
    pub deployments: Vec<DepTopo>,                     // DepTopo { box_ix, cfg: DeploymentConfig, checkout: usize /* Topology::checkouts index */,
                                                       //           autoscaler: Option<usize>, probes: Option<usize>, mesh: Option<usize>, max_pods: u32 }
    pub autoscalers: Vec<(usize, AutoscalerConfig, usize /* deployment */)>,
    pub probes: Vec<(usize, HealthProbesConfig)>, pub meshes: Vec<(usize, ServiceMeshConfig)>,
    pub gateways: Vec<GwTopo>,                         // GwTopo { box_ix, cfg: GatewayConfig, targets: Vec<Target> }
    pub chaos: Vec<(usize, ChaosConfig)>,
}
impl K8sTopo { pub fn is_empty(&self) -> bool; pub fn managing(&self, checkout: usize) -> Option<usize> }
pub(crate) fn max_pods(dep: &DeploymentConfig, checkout_replicas: u32, autoscaler: Option<&AutoscalerConfig>) -> u32
```

  The graph rules run in this order, so the first error is stable.
  - **Graph rules** (each failure names the first box, by its design order, that breaks the rule):
    1. `design: at most one cluster box`
    2. `<dep>: needs exactly one manages link`
    3. `<checkout>: managed by more than one deployment`
    4. `<hpa>: needs exactly one scales link`
    5. `<dep>: scaled by more than one autoscaler`
    6. `<probes>: needs exactly one probes link`
    7. `<dep>: more than one health_probes box`
    8. `<mesh>: needs exactly one sidecar link`
    9. `<dep>: more than one service_mesh box`
    10. `<gw>: needs at least one http target`
    11. `<chaos>: no box plays <role>`
    12. `<chaos>: pod_kill needs a checkout managed by a deployment`
  - **Value rules** (messages follow P2a): `positive` for counts/millis; `prob` for `loss`/`reset`; `dist` for every `Dist`. Then:
    - `<dep>: cpu_limit_millis must be ≥ cpu_request_millis`
    - `<dep>: termination.grace_ms must be ≥ termination.pre_stop_ms`
    - `<dep>: rollout surge and unavailable must be ≤ 100`
    - `<dep>: rollout max_surge_pct and max_unavailable_pct cannot both be 0`
    - `<hpa>: min_replicas must be ≤ max_replicas`
    - `<hpa>: min_replicas must be > 0 for a cpu metric`
    - `<hpa>: target_pct must be in 1..=1000`
    - `<hpa>: scale_down_window_ms must be ≤ 3600000`
    - `<probes>: liveness.timeout_ms must be ≤ liveness.period_ms` (and likewise per probe)
    - `<probes>: readiness.period_ms must be ≥ 1000` (period and timeout ≥ 1000, the Kubernetes 1 s minimum)
    - `<mesh>: retry_budget_pct must be ≤ 100`
    - `<mesh>: outlier.max_ejection_pct must be ≤ 100`
    - `<mesh>: sidecar.cpu_limit_millis must be ≥ sidecar.cpu_request_millis`
    - `<gw>: retry.retries must be ≤ 10`
    - `<cluster>: node_autoscaler.max_nodes must be ≥ nodes and ≤ 1000`
    - `<dep>: at most 256 pods (max_pods)`
  - **Not errors:** a CPU autoscaler on a deployment without `cpu_request_millis` (it is inert, K9), and a pod request larger than any node (Pending forever).

- [ ] **Step 0:** Re-read `validate.rs` in the current tree (P2b may have added kinds/roles). Append to whatever is there.
- [ ] **Step 1: Write the failing tests** in `tests/k8s_validate.rs`, using a local `k8s_base() -> Value`: P2a `base_design()` plus `dep` (manages checkout), `hpa` (cpu 70, 2..10), `probes`, `mesh`, `gw` between buyers and lb, `cluster`, and a `chaos` latency on `stock_store`.

```rust
type Mutation = (&'static str, Box<dyn Fn(&mut Value)>, &'static str);
#[test] fn accepts_full_k8s_design() { assert!(try_build(&request(k8s_base(), base_scenario(), "000000000000002a", 60_000)).is_ok()); }
#[test] fn rejects_invalid_k8s_designs() {
    let cases: Vec<Mutation> = vec![
        ("two clusters", Box::new(|d| push_box(d, json!({"id":"cluster-2", /* copy of cluster */})))), "design: at most one cluster box"),
        ("dep manages nothing", Box::new(|d| drop_link(d, "dep", "checkout")), "dep: needs exactly one manages link"),
        ("hpa min>max", Box::new(|d| set_box(d, "hpa", "/min_replicas", json!(11))), "hpa: min_replicas must be ≤ max_replicas"),
        ("hpa cpu min 0", Box::new(|d| set_box(d, "hpa", "/min_replicas", json!(0))), "hpa: min_replicas must be > 0 for a cpu metric"),
        ("two autoscalers", Box::new(|d| clone_box_with_link(d, "hpa", "hpa-2", "dep", "scales")), "dep: scaled by more than one autoscaler"),
        ("probe timeout>period", Box::new(|d| set_box(d, "probes", "/liveness/timeout_ms", json!(20_000))), "probes: liveness.timeout_ms must be ≤ liveness.period_ms"),
        ("huge autoscaler", Box::new(|d| set_box(d, "hpa", "/max_replicas", json!(1_000_000))), "dep: at most 256 pods (max_pods)"),
        ("chaos absent role", Box::new(|d| set_box(d, "chaos", "/target", json!("payment_provider"))), "chaos: no box plays payment_provider"),
        ("rollout both 0", Box::new(|d| set_box(d, "dep", "/rollout", json!({"kind":"rolling_update","at_ms":1,"max_surge_pct":0,"max_unavailable_pct":0,"set_replicas":null}))),
            "dep: rollout max_surge_pct and max_unavailable_pct cannot both be 0"),
        ("loss prob 2", Box::new(|d| set_box(d, "chaos", "/fault", json!({"kind":"loss","duration_ms":1,"prob":2.0}))), "chaos: fault.prob must be in [0, 1]"),
        ("gw no target", Box::new(|d| drop_link(d, "gw", "lb")), "gw: needs at least one http target"),
        ("wrong role", Box::new(|d| push_link(d, "hpa", "checkout", "scales")), "hpa: scales link to checkout (checkout) not allowed"),
    ];
    for (name, m, want) in cases { let mut d = k8s_base(); m(&mut d);
        let e = try_build(&request(d, base_scenario(), "000000000000002a", 60_000)).err().unwrap_or_else(|| panic!("{name}: accepted"));
        assert_eq!(e, want, "{name}"); }
}
#[test] fn autoscaler_without_cpu_request_is_valid() {
    let mut d = k8s_base(); set_box(&mut d, "dep", "/cpu_request_millis", Value::Null);
    assert!(try_build(&request(d, base_scenario(), "000000000000002a", 60_000)).is_ok());
}
#[test] fn probe_and_retry_budget_is_checked_at_build() {
    let mut d = k8s_base(); set_box(&mut d, "probes", "/liveness/period_ms", json!(1000)); set_box(&mut d, "gw", "/retry/retries", json!(10));
    let mut s = base_scenario(); set(&mut s, "/buyers/count", json!(5_000_000));
    assert_eq!(try_build(&request(d, s, "000000000000002a", 3_600_000)).err().unwrap(), "design: probes and retries exceed the attempt budget");
}
```

  The local helpers `push_box`, `push_link`, `drop_link`, `set_box(d, id, ptr, v)` and `clone_box_with_link` live in this test file. Because the name-item pass runs first, an error caused by a serde failure is prefixed `invalid params: <id>:`; the table uses only semantic errors.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_validate`. Expected: FAIL.
- [ ] **Step 3: Implement** `k8s/topo.rs` and the `validate.rs` hooks. The attempt-budget check lives in `lib.rs::build` (it needs `opts.end`).
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS. The P2a validate tests are unchanged, and so are the goldens.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Pure HPA maths (`k8s/hpa.rs`)

**Files:**
- Create: `sims/flashsale/model/src/k8s/hpa.rs` (unit tests inline)
- Modify: `sims/flashsale/model/src/k8s/mod.rs` (`pub(crate) mod hpa;`)

**Interfaces:**
- Produces:

```rust
pub(crate) const SYNC_NS: u64 = 15_000_000_000; pub(crate) const TOLERANCE: f64 = 0.1;
#[derive(Clone, Copy, Debug, PartialEq)] pub(crate) enum PodSample { Metric { usage: u64, request: u64 }, Missing { request: u64 }, Unready { request: u64 } }
pub(crate) fn recommend(current: u32, target_pct: u32, pods: &[PodSample]) -> u32        // K9 replica_calculator
pub(crate) fn recommend_average(current: u32, total: u64, target_avg: u64) -> u32        // external AverageValue (KEDA): ceil(total/target), tolerance applied
pub(crate) struct Stabilizer { /* VecDeque<(t_ns, rec)> */ }
impl Stabilizer { pub fn new() -> Self; pub fn push_and_stabilize(&mut self, now: u64, rec: u32, current: u32, down_window_ns: u64) -> u32 }
pub(crate) fn rate_limit(current: u32, desired: u32) -> u32                               // up ≤ max(2c, c+4); down unlimited
pub(crate) fn decide(current: u32, rec: u32, stab: &mut Stabilizer, now: u64, window_ns: u64, min: u32, max: u32) -> u32
```

  `usage` and `request` are CPU nanoseconds over the window, and millicores × window. Only their ratio matters, and every sum is `u64`.

- [ ] **Step 1: Write the failing tests** (inline `#[cfg(test)]`):

```rust
fn m(u: u64, r: u64) -> PodSample { PodSample::Metric { usage: u, request: r } }
#[test] fn within_tolerance_keeps_current() { assert_eq!(recommend(10, 100, &[m(109, 100); 10]), 10); assert_eq!(recommend(10, 100, &[m(91, 100); 10]), 10); }
#[test] fn outside_tolerance_scales() { assert_eq!(recommend(10, 100, &[m(111, 100); 10]), 12); assert_eq!(recommend(4, 70, &[m(210, 100); 4]), 12); }
#[test] fn unready_pods_count_zero_on_scale_up() {
    // 2 ready at 200% of 100% target + 2 unready: ratio 2.0 → with unready at 0: (400/400)=1.0 → within tolerance → keep 4
    assert_eq!(recommend(4, 100, &[m(200, 100), m(200, 100), PodSample::Unready { request: 100 }, PodSample::Unready { request: 100 }]), 4);
    assert_eq!(recommend(4, 100, &[m(300, 100), m(300, 100), PodSample::Unready { request: 100 }, PodSample::Unready { request: 100 }]), 6);
}
#[test] fn missing_metrics_count_full_on_scale_down() {
    // ready pods at 20%, one missing → treated as 100% of target: (20+20+100)/300=0.467 → ceil(0.467*3)=2
    assert_eq!(recommend(3, 100, &[m(20, 100), m(20, 100), PodSample::Missing { request: 100 }]), 2);
}
#[test] fn direction_reversal_keeps_current() { assert_eq!(recommend(2, 100, &[m(105, 100), PodSample::Missing { request: 100 }]), 2); }
#[test] fn scale_up_rate_limit() { assert_eq!(rate_limit(4, 12), 8); assert_eq!(rate_limit(10, 30), 20); assert_eq!(rate_limit(2, 10), 6); assert_eq!(rate_limit(10, 3), 3); }
#[test] fn scale_down_waits_full_window() {
    let (mut st, w) = (Stabilizer::new(), 300 * 1_000_000_000);
    assert_eq!(decide(10, 10, &mut st, 15 * S, w, 1, 20), 10);
    let mut t = 30 * S; while t < 315 * S { assert_eq!(decide(10, 3, &mut st, t, w, 1, 20), 10, "t={t}"); t += 15 * S; }
    assert_eq!(decide(10, 3, &mut st, 315 * S, w, 1, 20), 3);          // the rec at 15 s is not after 315−300
}
#[test] fn clamps_to_bounds() { let mut st = Stabilizer::new(); assert_eq!(decide(4, 100, &mut st, S, 0, 2, 9), 8); assert_eq!(decide(4, 0, &mut st, 2 * S, 0, 2, 9), 2); }
#[test] fn average_value_target() { assert_eq!(recommend_average(1, 95, 10), 10); assert_eq!(recommend_average(10, 105, 10), 10); assert_eq!(recommend_average(10, 300, 10), 30); }
// const S: u64 = 1_000_000_000;
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --lib k8s::hpa`. Expected: FAIL.
- [ ] **Step 3: Implement** per K9. `Stabilizer` drops entries with `t ≤ now − window` before taking the max. The `ceil` is `libm::ceil`.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale --lib && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Pure cluster binder, node autoscaler, rollout controller, CrashLoopBackOff

**Files:**
- Create: `sims/flashsale/model/src/k8s/cluster.rs`, `sims/flashsale/model/src/k8s/rollout.rs` (unit tests inline)
- Modify: `sims/flashsale/model/src/k8s/mod.rs` (two `mod` lines)

**Interfaces:**
- Produces:

```rust
// cluster.rs
pub(crate) struct Nodes { /* per node: cpu_free, mem_free, ready, cached: Vec<(u16 dep, u32 rev)> */ }
impl Nodes {
    pub fn new(count: u32, cpu: u32, mem: u32) -> Nodes;  pub fn unlimited() -> Nodes;
    pub fn bind(&mut self, cpu: u32, mem: u32) -> Option<u32>;          // first-fit, None = Pending
    pub fn release(&mut self, node: u32, cpu: u32, mem: u32);
    pub fn add_ready(&mut self) -> u32;                                  // a provisioned node joins
    pub fn cached(&self, node: u32, dep: u16, rev: u32) -> bool; pub fn mark_cached(&mut self, node: u32, dep: u16, rev: u32);
}
pub(crate) fn nodes_needed(pending_cpu: u64, pending_mem: u64, node_cpu: u32, node_mem: u32, ready: u32, provisioning: u32, max_nodes: u32) -> u32
pub(crate) fn backoff_delay_ns(restart_no: u32) -> u64                   // K11: min(10 s·2^(n−1), 300 s)
pub(crate) const BACKOFF_RESET_NS: u64 = 600_000_000_000;
// rollout.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(crate) struct RsCounts { pub old: u32, pub old_ready: u32, pub new: u32, pub new_ready: u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(crate) struct Step { pub create_new: u32, pub delete_old_unready: u32, pub delete_old_ready: u32, pub done: bool }
pub(crate) fn bounds(desired: u32, surge_pct: u32, unavail_pct: u32) -> (u32 /*max_total*/, u32 /*min_avail*/)
pub(crate) fn reconcile(desired: u32, surge_pct: u32, unavail_pct: u32, c: RsCounts) -> Step
```

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn first_fit_and_pending() { let mut n = Nodes::new(2, 1000, 1024);
    assert_eq!([n.bind(600, 1), n.bind(600, 1), n.bind(600, 1)], [Some(0), Some(1), None]); n.release(0, 600, 1); assert_eq!(n.bind(600, 1), Some(0)); }
#[test] fn unlimited_never_pends() { let mut n = Nodes::unlimited(); for _ in 0..1000 { assert!(n.bind(u32::MAX / 2, 1).is_some()); } }
#[test] fn node_autoscaler_respects_cap_and_inflight() {
    assert_eq!(nodes_needed(2500, 0, 1000, 1024, 2, 0, 10), 3); assert_eq!(nodes_needed(2500, 0, 1000, 1024, 2, 1, 10), 2);
    assert_eq!(nodes_needed(2500, 0, 1000, 1024, 9, 0, 10), 1); assert_eq!(nodes_needed(0, 4096, 1000, 1024, 1, 0, 10), 4); }
#[test] fn crashloop_backoff_sequence() { let s = 1_000_000_000;
    assert_eq!((1..=7).map(backoff_delay_ns).collect::<Vec<_>>(), [10*s, 20*s, 40*s, 80*s, 160*s, 300*s, 300*s]); }
#[test] fn surge_and_unavailable_rounding() { assert_eq!(bounds(4, 25, 25), (5, 3)); assert_eq!(bounds(10, 25, 25), (13, 8)); assert_eq!(bounds(1, 25, 25), (2, 1)); assert_eq!(bounds(3, 0, 10), (3, 2)); }
#[test] fn rolling_update_walkthrough_d4() {
    let r = |c| reconcile(4, 25, 25, c);
    assert_eq!(r(RsCounts { old: 4, old_ready: 4, new: 0, new_ready: 0 }), Step { create_new: 1, delete_old_unready: 0, delete_old_ready: 1, done: false });
    assert_eq!(r(RsCounts { old: 3, old_ready: 3, new: 1, new_ready: 1 }), Step { create_new: 1, delete_old_unready: 0, delete_old_ready: 1, done: false });
    assert_eq!(r(RsCounts { old: 1, old_ready: 1, new: 3, new_ready: 3 }), Step { create_new: 1, delete_old_unready: 0, delete_old_ready: 1, done: false });
    assert_eq!(r(RsCounts { old: 0, old_ready: 0, new: 4, new_ready: 4 }).done, true);
}
#[test] fn shrinking_rollout_drops_to_min_available() {   // Zalando: HPA had old at 6, manifest sets 4
    assert_eq!(reconcile(4, 25, 25, RsCounts { old: 6, old_ready: 6, new: 0, new_ready: 0 }),
               Step { create_new: 0, delete_old_unready: 0, delete_old_ready: 3, done: false });
}
#[test] fn unready_old_pods_go_first() {   // max_down = 4 − 3 − 0 = 1: one unready old pod goes, no ready one
    assert_eq!(reconcile(4, 25, 25, RsCounts { old: 4, old_ready: 2, new: 0, new_ready: 0 }), Step { create_new: 1, delete_old_unready: 1, delete_old_ready: 0, done: false });
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --lib k8s::`. Expected: FAIL.
- [ ] **Step 3: Implement** per K3, K8 and K11. `reconcile` computes `create_new` from the counts *before* the deletes in the same step (both happen at one instant).
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale --lib && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Pod lifecycle wiring: pods as replicas, endpoints, scheduling, startup, CPU

**Files:**
- Create: `sims/flashsale/model/src/k8s/pods.rs`, `sims/flashsale/model/tests/k8s_pods.rs`
- Modify (Step 0: re-read each):
  - `k8s/mod.rs`: `K8sState`, `K8sEvent`, `K8sHandles`, `init_k8s`, `handle_k8s`, `k8s_summary`.
  - `model.rs`:
    - field `k8s: Option<Box<K8sState>>`;
    - `Event::K8s(K8sEvent)` and its `trace_key` arm;
    - `init` calls `init_k8s` after P2a's init when `!topo.k8s.is_empty()`;
    - `init` skips static replicas for managed checkouts;
    - `route` returns `Option<usize>` with the `Target::Pods` arm (K6) and `send` fails fast on `None`;
    - the app-segment start/finish hooks for CPU cores (K5);
    - `respond` sets `Attempt.server_done`;
    - `sim_summary` passes `k8s_summary()`.
  - `entities.rs`: `Attempt` gains `server_done: bool`.
  - `metrics.rs`: `ERROR_CODES` gains `no_endpoints`, `reset`, `overflow`, `gateway_timeout`, with index consts.
  - `truth.rs`: `SummaryInput` / `build_summary` take `k8s: Option<K8sSummary>`.
  - `tests/common/mod.rs`: the helpers below.

**Interfaces:**
- Consumes: `K8sTopo`, `max_pods` (Task 2); `Nodes`, `nodes_needed` (Task 4).
- Produces:
  - **`K8sEvent` (Copy):** `PodPhaseDone { pod: u32, r#gen: u32 }`, `NodeReady { node: u32 }`, `EndpointRemove { pod: u32, r#gen: u32 }`. Later tasks append variants. Each variant's `trace_parts() -> (u64 kind ≥ 100, u32 id, u32 second)`.
  - **`impl FlashSale` (pods.rs):**
    - `create_pod(ctx, dep) -> u32`
    - `bind_pending(ctx)`
    - `pod_ready(ctx, slot)` / `pod_not_ready(ctx, slot)`
    - `endpoint_add` / `endpoint_remove`
    - `pick_endpoint(&mut self, checkout: usize, alg: LbAlgorithm, stream: Option<usize /*lb*/>) -> Option<usize /*replica*/>`
    - `set_desired(ctx, dep, n)` (the ReplicaSet controller: create or delete per K2 order)
    - `delete_pod(ctx, slot)` (graceful; Task 6 fills in K7)
    - `pod_gauges(ctx, dep)`
  - **Gauges:** `pods`, `pods_desired`, `pod_phase`, `nodes` (K17), set at every transition.
  - **Summary:** `DeploymentOutcome` `pods_created`, `min_ready`, `max_ready`, `final_ready`; `PodEvent` `created` / `ready`.
  - **`tests/common` helpers:**
    - `pub fn push_box(d: &mut Value, b: Value)`, `pub fn push_link(d: &mut Value, from: &str, to: &str, role: &str)`;
    - `pub fn with_deployment(d: Value, cpu_request: Option<u32>, startup_ms: (u64, u64, u64)) -> Value`: box `dep` with constant startup phases in ms, `cpu_limit_millis` null, memory 256, termination `{0, 30000, 0}`, rollout none, plus link `dep→checkout manages`;
    - `pub fn with_cluster(d: Value, nodes: u32, node_cpu: u32, node_autoscaler: Value) -> Value`: box `cluster`, node memory 65 536;
    - `pub fn k8s(r: &Run) -> K8sSummary`;
    - `pub fn pod_events(r: &Run, kind: &str) -> Vec<(u64, u32)>`;
    - `pub fn gauge_at(r: &Run, id: &str, t_ns: u64) -> f64` (the value in the bucket containing `t_ns`; gauges carry forward).

- [ ] **Step 0:** Re-read `model.rs` (`init`, `route`, `send`, `respond`, the app-segment scheduling sites, `handle`, `sim_summary`), `entities.rs` (`Attempt`) and `metrics.rs`. Record any P2b renames.
- [ ] **Step 1: Write the failing tests** `tests/k8s_pods.rs`:

```rust
fn dep_tiny(replicas: u32) -> Value { let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(replicas)); with_deployment(d, Some(500), (1000, 10_000, 5000)) }
#[test] fn initial_pods_ready_at_zero() {
    let r = run(&request(dep_tiny(3), scenario(30, 100, 1000), "000000000000002a", 5_000));
    assert_eq!(gauge_at(&r, r#"pods{box="dep",state="ready"}"#, 0), 3.0);
    assert_eq!(k8s(&r).deployments[0].pods_created, 3); assert_eq!(r.engine.model().outcome_counts().ok, 30);
}
#[test] fn pending_pod_waits_for_provisioned_node_then_startup() {
    let d = with_cluster(dep_tiny(3), 1, 1000, json!({"kind":"karpenter","max_nodes":2,"provision_time":{"kind":"constant","ns":60_000_000_000u64}}));
    let r = run(&request(d, scenario(1, 100, 1000), "000000000000002a", 90_000));
    assert_eq!(gauge_at(&r, r#"pods{box="dep",state="pending"}"#, 0), 1.0);
    assert_eq!(pod_events(&r, "ready").iter().filter(|e| e.0 > 0).map(|e| e.0).collect::<Vec<_>>(), [76_000_000_000]);  // 60 + 1 + 10 + 5 s
    assert_eq!(gauge_at(&r, r#"nodes{box="cluster",state="ready"}"#, 61_000_000_000), 2.0);
}
#[test] fn cached_image_skips_pull() {   // two pending 500m pods bind to one new node at 60 s: the first pulls, the second hits the cache
    let d = with_cluster(dep_tiny(4), 1, 1000, json!({"kind":"karpenter","max_nodes":2,"provision_time":{"kind":"constant","ns":60_000_000_000u64}}));
    let r = run(&request(d, scenario(1, 100, 1000), "000000000000002a", 90_000));
    let late: Vec<u64> = pod_events(&r, "ready").iter().filter(|e| e.0 > 0).map(|e| e.0).collect();
    assert_eq!(late, [66_000_000_000, 76_000_000_000]);   // 60+1+0+5 and 60+1+10+5
}
#[test] fn no_ready_pods_fail_fast() {
    let d = with_cluster(dep_tiny(2), 1, 100, json!({"kind":"none"}));           // 500m pods never fit a 100m node
    let r = run(&request(d, scenario(50, 100, 1000), "000000000000002a", 30_000)); let o = r.engine.model().outcome_counts();
    assert_eq!((o.ok, o.error, o.unresolved_attempts), (0, 50, 0));
    assert_eq!(r.counters[r#"errors_total{box="checkout",code="no_endpoints"}"#], 50); assert!(!r.summary.truncated);
}
#[test] fn cpu_limit_slows_app_work() {
    let base = |lim: Value| { let mut d = dep_tiny(1); set(&mut d, "/boxes/3/cpu_limit_millis", lim); summary(&run(&request(d, scenario(1, 10, 1), "000000000000002a", 5_000))).latency.p50_ns };
    let (free, half) = (base(Value::Null), base(json!(500)));
    assert_eq!(half - free, 2_000_000);                                            // app 2 ms runs 4 ms at 500m
}
#[test] fn lb_routes_only_to_endpoints() {
    let mut b = base_design(); set(&mut b, "/boxes/2/replicas", json!(3));
    let r = run(&request(with_deployment(b, Some(500), (0, 0, 0)), base_scenario(), "000000000000002a", 60_000));
    assert_eq!(r.engine.model().replica_requests().iter().filter(|&&n| n > 0).count(), 3);
}
```

  The cache rule this pins: a node is marked "cached" for `(dep, revision)` when the first pod *binds* (its pull starts), which matches kubelet de-duplicating concurrent pulls of one image. Pods bound at the same instant bind in creation order.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_pods`. Expected: FAIL.
- [ ] **Step 3: Implement** K2–K6 wiring per the Interfaces block. Register K8s handles only when `topo.k8s` is non-empty, and keep every P2a-only code path byte-identical.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS, with every existing golden unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Rolling update, termination (preStop, grace, endpoint lag), kill semantics

**Files:**
- Create: `sims/flashsale/model/tests/k8s_rollout.rs`
- Modify:
  - `k8s/pods.rs`: `delete_pod` (graceful K7) and `kill_pod`;
  - `k8s/mod.rs`: events `RolloutStart { dep }`, `StopAccepting { pod, gen }`, `GraceExpired { pod, gen }`; rollout state; summary fields `rollout_done_ns` / `min_ready_during_rollout`; pod events `terminating` / `deleted` / `killed`;
  - `postgres.rs` (Step 0): `Db::kill_txn(&mut self, ctx, txn)` (rollback: release lock and wake waiters, discard writes, emit `Abort{ConnectionReset}`);
  - `resources.rs`: `Gate::close(&mut self, n: u32)` and `Pool::close_all(&mut self, gate: &mut Gate)`;
  - `entities.rs`: `Attempt.killed: bool`;
  - `model.rs`: a respond-side check of a pod that no longer accepts → `reset`; events for `killed` attempts are ignored;
  - `tests/common/mod.rs`: `pub fn with_rollout(d: Value, at_ms: u32, surge: u32, unavail: u32, set_replicas: Option<u32>) -> Value` (sets `dep.rollout`) and `pub fn set_box(d: &mut Value, id: &str, ptr: &str, v: Value)`.

**Interfaces:**
- Consumes: `reconcile`, `bounds` (Task 4); pod functions (Task 5).
- Produces: `kill_pod(ctx, slot, reason: KillReason { Grace, Chaos, Liveness })`. Tasks 7 and 8 use it.

- [ ] **Step 0:** Re-read `postgres.rs` (`Txn`, the lock manager entry points, `abort`) and `resources.rs`.
- [ ] **Step 1: Write the failing tests:**

```rust
fn roll(replicas: u32, set_to: Option<u32>, buyers: u32) -> Run {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(replicas));
    let d = with_rollout(with_deployment(d, Some(500), (0, 2000, 3000)), 10_000, 25, 25, set_to);
    run(&request(d, scenario(buyers, 1_000_000, 60_000), "000000000000002a", 60_000))
}
#[test] fn rolling_update_dip_and_finish_d4() {
    let r = roll(4, None, 100); let dep = &k8s(&r).deployments[0];
    assert_eq!((dep.min_ready_during_rollout, dep.rollout_done_ns, dep.final_ready), (Some(3), Some(30_000_000_000), 4));
    assert!(r.buckets.iter().all(|b| b.gauges.get(r#"pods_desired{box="dep"}"#).is_none_or(|&v| v == 4.0)));
    let counted_max = r.buckets.iter().map(|b| ["pending","starting","ready"].iter().map(|s| b.gauges[&format!(r#"pods{{box="dep",state="{s}"}}"#)]).sum::<f64>()).fold(0.0, f64::max);
    assert!(counted_max <= 5.0, "{counted_max}");          // create + delete happen at one instant; the gauge sees ≤ max_total
}
#[test] fn rollout_that_sets_fewer_replicas_halves_capacity() {   // Zalando
    assert_eq!(k8s(&roll(6, Some(4), 100)).deployments[0].min_ready_during_rollout, Some(3));
    assert_eq!(k8s(&roll(6, None, 100)).deployments[0].min_ready_during_rollout, Some(5));
}
#[test] fn no_prestop_drain_drops_requests_with_endpoint_lag() {
    let go = |pre_stop: u32| { let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(4));
        let mut d = with_rollout(with_deployment(d, Some(500), (0, 0, 1000)), 10_000, 25, 25, None);
        set_box(&mut d, "dep", "/termination", json!({"pre_stop_ms": pre_stop, "grace_ms": 30_000, "endpoint_lag_ms": 2000}));
        run(&request(d, scenario(20_000, 1_000_000, 40_000), "000000000000002a", 40_000)) };
    assert!(go(0).counters.get(r#"errors_total{box="checkout",code="reset"}"#).copied().unwrap_or(0) > 0);
    assert_eq!(go(5000).counters.get(r#"errors_total{box="checkout",code="reset"}"#).copied().unwrap_or(0), 0);
}
#[test] fn grace_expiry_kills_in_flight() {   // app 50 s > grace 1 s: the in-flight request is reset at t0 + 1 s
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":50_000_000_000u64}));
    let mut d = with_rollout(with_deployment(d, Some(500), (0, 0, 0)), 1_000, 0, 100, None);
    set_box(&mut d, "dep", "/termination", json!({"pre_stop_ms": 0, "grace_ms": 1000, "endpoint_lag_ms": 0}));
    let r = run(&request(d, scenario(1, 10, 1), "000000000000002a", 60_000));
    assert_eq!(pod_events(&r, "killed"), [(2_000_000_000, 0)]); assert_eq!(r.engine.model().outcome_counts().error, 1);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_rollout`. Expected: FAIL.
- [ ] **Step 3: Implement** K7 and K8. `kill_txn` reuses the existing abort/unlock path, so lock waiters wake in FIFO order as in P2a.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: Chaos box: network faults on roles, pod kill

**Files:**
- Create: `sims/flashsale/model/src/k8s/chaos.rs`, `sims/flashsale/model/tests/k8s_chaos.rs`
- Modify:
  - `k8s/mod.rs`: events `ChaosStart { chaos }`, `ChaosEnd { chaos }`, `Delayed { attempt, r#gen, at: LinkHop }`; `chaos_active` gauges.
  - `model.rs` (Step 0): one hook where a routed request is handed to a pod (the `checkout` link) and one where a payment call is scheduled (the `payment_provider` link).
  - `postgres.rs`: one hook at statement submit (the `stock_store` link). It returns `LinkVerdict`, and on `Lost` it calls the existing `arm_wait_timeout` without scheduling `StmtDone`.
  - `tests/common/mod.rs`: `pub fn with_chaos(d: Value, id: &str, target: &str, at_ms: u32, fault: Value) -> Value`.

**Interfaces:**
- Produces:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(crate) enum LinkHop { Checkout, StockStore, PaymentProvider }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(crate) enum LinkVerdict { Pass, Delay(u64), Lost, Reset }
impl FlashSale { pub(crate) fn link_verdict(&mut self, hop: LinkHop, box_ix: usize) -> LinkVerdict }   // K12; Pass at once when no chaos is active (no draw)
```

- [ ] **Step 1: Write the failing tests:**

```rust
fn chaos_run(target: &str, at_ms: u32, fault: Value, buyers: u32, window_ms: u32) -> Run {
    let d = with_chaos(with_pay(tiny(json!({"kind":"conditional_update"}), "read_committed"), 1_000_000, 0.0, 2000), "chaos-1", target, at_ms, fault);
    run(&request(d, scenario(buyers, 1_000_000, window_ms), "000000000000002a", 60_000))
}
#[test] fn stock_store_latency_adds_per_statement() {
    let lat = |f: Value| summary(&chaos_run("stock_store", 0, f, 1, 1)).latency.p50_ns;
    let diff = lat(json!({"kind":"latency","duration_ms":60_000,"add":{"kind":"constant","ns":50_000_000}})) - lat(json!({"kind":"latency","duration_ms":1,"add":{"kind":"constant","ns":0}}));
    assert!(diff >= 50_000_000 && diff % 50_000_000 == 0, "{diff}");
}
#[test] fn payment_partition_restores_inside_window_only() {
    let r = chaos_run("payment_provider", 2_000, json!({"kind":"partition","duration_ms":2_000}), 100, 10_000);
    let p = r.engine.model().payment_view(); assert!(p.timed_out > 0 && p.captured > 0); assert_eq!(p.late_captures, 0);
}
#[test] fn checkout_reset_fails_requests_in_window() {
    let r = chaos_run("checkout", 0, json!({"kind":"reset","duration_ms":60_000,"prob":1.0}), 20, 1000);
    assert_eq!(r.counters[r#"errors_total{box="checkout",code="reset"}"#], 20);
}
#[test] fn chaos_outside_run_keeps_result_hash() {
    let base = run(&request(tiny(json!({"kind":"conditional_update"}), "read_committed"), scenario(200, 50, 1000), "000000000000002a", 30_000));
    let d = with_chaos(tiny(json!({"kind":"conditional_update"}), "read_committed"), "chaos-1", "stock_store", 3_000_000, json!({"kind":"partition","duration_ms":1}));
    assert_eq!(run(&request(d, scenario(200, 50, 1000), "000000000000002a", 30_000)).summary.result_hash, base.summary.result_hash);
}
#[test] fn pod_kill_replaces_pods() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(3));
    let d = with_chaos(with_deployment(d, Some(500), (0, 1000, 1000)), "chaos-1", "checkout", 5_000, json!({"kind":"pod_kill","count":2}));
    let r = run(&request(d, scenario(100, 1_000, 10_000), "000000000000002a", 20_000)); let dep = &k8s(&r).deployments[0];
    assert_eq!((pod_events(&r, "killed").len(), dep.pods_created, dep.final_ready, dep.min_ready), (2, 5, 3, 1));
}
#[test] fn pod_kill_mid_txn_rolls_back() {
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(2));
    set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":500_000_000}));
    let d = with_chaos(with_pay(with_deployment(d, Some(500), (0, 0, 0)), 1_000_000, 0.0, 2000), "chaos-1", "checkout", 100, json!({"kind":"pod_kill","count":2}));
    let r = run(&request(d, scenario(10, 5, 50), "000000000000002a", 30_000)); let s = summary(&r);   // summary builds: no panic
    assert_eq!(s.checks[0].value, 0.0);                                                  // oversold = 0
    let m = r.engine.model(); assert_eq!(m.stock_view(0).lost_updates, 0); assert!(!r.summary.truncated);
    assert!(r.counters[r#"requests_total{box="pg",outcome="abort"}"#] > 0);             // rolled-back txns counted as aborts
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_chaos`. Expected: FAIL.
- [ ] **Step 3: Implement** K12. With no chaos box, `link_verdict` returns `Pass` before touching any state, so the P2a paths stay identical.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Health probes, restarts, CrashLoopBackOff

**Files:**
- Create: `sims/flashsale/model/src/k8s/probes.rs`, `sims/flashsale/model/tests/k8s_probes.rs`
- Modify:
  - `k8s/mod.rs`: events `ProbeTick { pod, r#gen, probe: u8 }`, `ProbeTimeout { attempt }`, `RestartDone { pod, r#gen }`; `restarts_total`; pod events `restarted` / `not_ready`.
  - `entities.rs` (Step 0): `TxnKind::Probe`; `Attempt.probe: u32` (`NONE` or `slot << 2 | kind`); `pub const PROBE: u32 = u32::MAX` (buyer marker).
  - `postgres.rs`: `program(_, TxnKind::Probe) = PROBE` (one plain read, no lock, no commit, no order).
  - `model.rs`: probe guards at every `buyers[..]` index site (K10); a probe result goes to `probe_done`.
  - `tests/common/mod.rs`:
    - `pub fn probe(check: &str, delay_ms: u32, period_ms: u32, timeout_ms: u32, threshold: u32) -> Value` (enabled);
    - `pub fn probe_off() -> Value`;
    - `pub fn with_probes(d: Value, liveness: Value, readiness: Value, startup: Value) -> Value` (box `probes`, link `probes→dep probes`).

**Interfaces:**
- Consumes: `kill_pod(.., KillReason::Liveness)` (Task 6); `backoff_delay_ns`, `BACKOFF_RESET_NS` (Task 4); `link_verdict(StockStore, ..)` for the probe statement (Task 7).

- [ ] **Step 1: Write the failing tests:**

```rust
fn probed(replicas: u32, app_init_ms: u64, live: Value, ready: Value, start: Value) -> Value {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(replicas));
    with_probes(with_deployment(d, Some(500), (0, 0, app_init_ms)), live, ready, start)
}
#[test] fn liveness_on_db_restarts_every_pod_together() {
    let d = with_chaos(probed(6, 5000, probe("database", 0, 10_000, 1000, 3), probe_off(), probe_off()),
        "chaos-1", "stock_store", 5_000, json!({"kind":"latency","duration_ms":60_000,"add":{"kind":"constant","ns":2_000_000_000u64}}));
    let r = run(&request(d, scenario(600, 1_000_000, 60_000), "000000000000002a", 60_000));
    let first: Vec<u64> = pod_events(&r, "restarted").iter().filter(|e| e.0 < 32_000_000_000).map(|e| e.0).collect();
    assert_eq!(first, vec![31_000_000_000; 6]);            // probes fail at 11, 21, 31 s (timeout 1 s): all six at once
}
#[test] fn liveness_on_process_survives_db_latency() {
    let d = with_chaos(probed(6, 5000, probe("process", 0, 10_000, 1000, 3), probe_off(), probe_off()),
        "chaos-1", "stock_store", 5_000, json!({"kind":"latency","duration_ms":60_000,"add":{"kind":"constant","ns":2_000_000_000u64}}));
    assert_eq!(k8s(&run(&request(d, scenario(600, 1_000_000, 60_000), "000000000000002a", 60_000))).deployments[0].restarts, 0);
}
#[test] fn crashloop_without_startup_probe_is_bounded() {   // replacement pod starts at 5 s; init 40 s never fits 3 × 10 s
    let d = with_chaos(probed(1, 40_000, probe("process", 0, 10_000, 1000, 3), probe_off(), probe_off()),
        "chaos-1", "checkout", 5_000, json!({"kind":"pod_kill","count":1}));
    let r = run(&request(d, scenario(1, 10, 1), "000000000000002a", 120_000));
    assert_eq!(pod_events(&r, "restarted").iter().map(|e| e.0).collect::<Vec<_>>(), [25_000_000_000, 55_000_000_000, 95_000_000_000]);
    assert!(r.summary.events_processed < 10_000); assert!(!r.summary.truncated);
}
#[test] fn startup_probe_protects_slow_start() {
    let d = with_chaos(probed(1, 40_000, probe("process", 0, 10_000, 1000, 3), probe_off(), probe("process", 0, 10_000, 1000, 6)),
        "chaos-1", "checkout", 5_000, json!({"kind":"pod_kill","count":1}));
    let r = run(&request(d, scenario(1, 10, 1), "000000000000002a", 120_000));
    assert!(pod_events(&r, "restarted").is_empty()); assert_eq!(pod_events(&r, "ready").iter().filter(|e| e.0 > 0).map(|e| e.0).collect::<Vec<_>>(), [45_000_000_000]);
}
#[test] fn readiness_failure_removes_endpoint_without_restart() {   // threads 1, app 3 s: process readiness probes time out behind requests
    let mut d = probed(2, 0, probe_off(), probe("process", 0, 2_000, 1000, 1), probe_off()); set(&mut d, "/boxes/1/threads_per_replica", json!(1));
    set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":3_000_000_000u64}));
    let r = run(&request(d, scenario(40, 1000, 10_000), "000000000000002a", 30_000));
    assert!(!pod_events(&r, "not_ready").is_empty()); assert_eq!(k8s(&r).deployments[0].restarts, 0);
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_probes`. Expected: FAIL.
- [ ] **Step 3: Implement** K10 and K11 per the Interfaces block. A database probe whose pool is exhausted queues (`PoolGrant::Queued`) and times out like any other probe; `TooManyClients` counts as a failure.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings -A dead_code`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: metrics-server scrape and HPA wiring

**Files:**
- Create: `sims/flashsale/model/src/k8s/autoscale.rs`, `sims/flashsale/model/tests/k8s_hpa.rs`
- Modify:
  - `k8s/mod.rs`: events `Scrape`, `HpaSync { autoscaler }`; per-pod CPU window counters; gauges `pod_cpu_pct`, `hpa_desired`, `hpa_metric_pct`, `hpa_inert`; `ScaleEvent`s.
  - `tests/common/mod.rs`: `pub fn with_autoscaler(d: Value, min: u32, max: u32, metric: Value) -> Value` (box `hpa`, `scale_down_window_ms` 300 000, link `hpa→dep scales`) and `pub fn cpu_metric(target_pct: u32, source: &str) -> Value`.

**Interfaces:**
- Consumes: `recommend`, `decide`, `Stabilizer`, `SYNC_NS` (Task 3); `set_desired` (Task 5); rollout re-`reconcile` on desired change (Task 6).
- Produces: `impl FlashSale { fn scrape(ctx); fn hpa_sync(ctx, a: usize) }`. From this task on, clippy runs **strict** (no `-A dead_code`): every pure module is now wired, except `keda.rs`, which does not exist yet.

- [ ] **Step 1: Write the failing tests:**

```rust
fn scaled(min: u32, max: u32, cpu_request: Option<u32>, app_init_ms: u64) -> Value {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(min)); set(&mut d, "/boxes/1/threads_per_replica", json!(2));
    set(&mut d, "/boxes/1/app_time", json!({"kind":"constant","ns":8_000_000}));
    with_autoscaler(with_deployment(d, cpu_request, (0, 0, app_init_ms)), min, max, cpu_metric(70, "resource"))
}
fn overload(d: Value, ms: u64) -> Run { run(&request(d, scenario(40_000, 10_000_000, 60_000), "000000000000002a", ms)) }
#[test] fn first_scale_up_at_first_sync() {
    let k = k8s(&overload(scaled(2, 20, Some(500), 5000), 60_000));
    let e = &k.scale_events[0]; assert_eq!((e.t_ns, e.from), (15_000_000_000, 2)); assert!(e.to <= 6 && e.to > 2, "{e:?}");   // max(2·2, 2+4)
}
#[test] fn every_step_respects_rate_limit() {
    for e in k8s(&overload(scaled(2, 40, Some(500), 5000), 120_000)).scale_events.iter().filter(|e| e.to > e.from) {
        assert!(e.to <= (2 * e.from).max(e.from + 4), "{e:?}"); assert_eq!(e.t_ns % 15_000_000_000, 0);
    }
}
#[test] fn hpa_inert_without_cpu_request() {
    let r = overload(scaled(2, 20, None, 5000), 60_000);
    assert!(k8s(&r).scale_events.is_empty()); assert_eq!(gauge_at(&r, r#"hpa_inert{box="hpa"}"#, 59_000_000_000), 1.0);
}
#[test] fn scale_down_waits_for_window() {    // load stops at 60 s
    let k = k8s(&overload(scaled(2, 20, Some(500), 5000), 420_000));
    let up_last = k.scale_events.iter().filter(|e| e.to > e.from).map(|e| e.t_ns).max().unwrap();
    let down = k.scale_events.iter().find(|e| e.to < e.from).expect("scales down");
    assert!(down.t_ns >= 360_000_000_000 && down.t_ns > up_last + 285_000_000_000, "{down:?}");
}
#[test] fn slow_start_pods_dampen_next_step() {   // unready pods count 0%: the 30 s decision is no larger than with instant start
    let at30 = |init_ms| gauge_at(&overload(scaled(2, 40, Some(500), init_ms), 45_000), r#"hpa_desired{box="hpa"}"#, 30_000_000_001);
    assert!(at30(60_000) <= at30(0), "{} vs {}", at30(60_000), at30(0));
}
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_hpa`. Expected: FAIL.
- [ ] **Step 3: Implement** K9 wiring. Build `PodSample`s from `K8sState.pods` in slot order. The scrape resets the window counters, then the sync reads them (same instant, scrape first, K16).
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Service mesh (sidecar limit, CPU, outlier ejection, retries + budget) and gateway

**Files:**
- Create: `sims/flashsale/model/src/k8s/mesh.rs`, `sims/flashsale/model/tests/k8s_mesh.rs`
- Modify:
  - `k8s/mod.rs`: events `SidecarDone { attempt, r#gen }`, `HopTimeout { attempt, r#gen }`, `HopRetry { attempt }`, `GatewayTimeout { attempt }`, `EjectionEnd { pod, r#gen }`; mesh/gateway counters.
  - `entities.rs` (Step 0): `Attempt.parent: u32`, `Attempt.superseded: bool`, `Attempt.hop_tries: [u8; 2]` (gateway, mesh), `Attempt.via_gateway: u16`.
  - `model.rs`: `route` `Target::Gateway` arm; the pod-entry hook goes through the sidecar gate when meshed; `respond` passes through `hop_result` before `client_result`; `client_result` drops superseded attempts; `ClientTimeout` for a child uses the parent's deadline.
  - `tests/common/mod.rs`:
    - `pub fn mesh(max_conc: u32, max_pending: u32, retries: u32, per_try_ms: u32) -> Value` (budget 20, outlier enabled 5 / 30 000 / 10, sidecar request 100, limit 1000, `cpu_per_request` constant 100 µs, backoff none);
    - `pub fn with_mesh(d: Value, m: Value) -> Value` (box `mesh`, link `mesh→dep sidecar`);
    - `pub fn with_gateway(d: Value, timeout_ms: u32, retries: u32, per_try_ms: u32) -> Value` (box `gw`, re-points the buyers' http link to `gw`, adds `gw→<old target> http`).

**Interfaces:**
- Consumes: K13, K14; `kill_pod` is not used here; `pick_endpoint` (Task 5); `backoff_ns` (landed).
- Produces: `impl FlashSale { fn sidecar_admit(ctx, a, slot) -> bool; fn hop_result(ctx, a, o) -> bool /* true = consumed by a retry */; fn spawn_child(ctx, parent, hop) }`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn meshed(replicas: u32, m: Value, idempotency: bool) -> Value {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut d, "/boxes/1/replicas", json!(replicas));
    set(&mut d, "/boxes/1/idempotency", json!(idempotency)); with_mesh(with_deployment(d, Some(500), (0, 0, 0)), m)
}
#[test] fn sidecar_limit_overflows() {
    let r = run(&request(meshed(1, mesh(2, 0, 0, 0), true), scenario(50, 1000, 1), "000000000000002a", 30_000));
    assert!(r.counters[r#"mesh_overflow_total{box="mesh"}"#] > 0);
    assert_eq!(r.counters[r#"errors_total{box="checkout",code="overflow"}"#], r.counters[r#"mesh_overflow_total{box="mesh"}"#]);
}
#[test] fn mesh_retries_duplicate_orders_without_idempotency() {   // per-try 1 ms < app 2 ms: every try is retried while the first still runs
    let dup = |idem| summary(&run(&request(meshed(2, mesh(64, 64, 2, 1), idem), scenario(50, 1000, 1000), "000000000000002a", 30_000)))
        .checks.iter().find(|c| c.id == CheckId::DuplicateOrders).unwrap().value;
    assert!(dup(false) > 0.0); assert_eq!(dup(true), 0.0);
}
#[test] fn retry_budget_caps_retries() {
    let r = run(&request(with_chaos(meshed(4, mesh(64, 64, 3, 0), true), "chaos-1", "stock_store", 0, json!({"kind":"reset","duration_ms":60_000,"prob":1.0})),
        scenario(2000, 1000, 1000), "000000000000002a", 30_000));
    let (retries, reqs) = (r.counters[r#"mesh_retries_total{box="mesh"}"#], 2000u64);
    assert!(retries > 0 && retries < reqs * 3, "{retries}");        // without the budget every request would retry 3 times
}
#[test] fn outlier_ejection_capped() {
    let r = run(&request(with_chaos(meshed(10, mesh(64, 64, 0, 0), true), "chaos-1", "checkout", 0, json!({"kind":"reset","duration_ms":60_000,"prob":1.0})),
        scenario(500, 1000, 5000), "000000000000002a", 30_000));
    assert!(r.counters[r#"mesh_ejections_total{box="mesh"}"#] >= 1);
    assert!(r.engine.model().max_concurrent_ejections() <= 1);      // max(1, floor(10% × 10))
}
#[test] fn sidecar_cpu_dilutes_resource_metric() {   // big idle sidecar request: Resource sees lower utilisation than ContainerResource
    let first_up = |src: &str| { let mut m = mesh(64, 64, 0, 0); set(&mut m, "/sidecar/cpu_request_millis", json!(2000)); set(&mut m, "/sidecar/cpu_limit_millis", json!(2000));
        let mut d = with_autoscaler(meshed(2, m, true), 2, 20, cpu_metric(70, src)); set_box(&mut d, "checkout", "/app_time", json!({"kind":"constant","ns":8_000_000}));
        k8s(&run(&request(d, scenario(40_000, 10_000_000, 60_000), "000000000000002a", 60_000))).scale_events.first().map(|e| e.t_ns) };
    assert!(first_up("container_resource").is_some()); assert!(first_up("resource").is_none_or(|t| t > first_up("container_resource").unwrap()));
}
#[test] fn gateway_timeout_and_retries_stack() {
    let mut base = tiny(json!({"kind":"conditional_update"}), "read_committed"); set(&mut base, "/boxes/1/app_time", json!({"kind":"constant","ns":50_000_000}));
    let r = run(&request(with_gateway(base, 20, 0, 0), scenario(10, 100, 100), "000000000000002a", 30_000));
    assert_eq!(r.counters[r#"errors_total{box="checkout",code="gateway_timeout"}"#], 10);
    let mut s = scenario(10, 100, 100); set(&mut s, "/buyers/retry", json!({"max_attempts":2,"backoff":{"kind":"none"}}));
    let d = with_chaos(with_gateway(meshed(2, mesh(64, 64, 1, 0), true), 5000, 1, 0), "chaos-1", "checkout", 0, json!({"kind":"reset","duration_ms":60_000,"prob":1.0}));
    let reqs: u64 = run(&request(d, s, "000000000000002a", 30_000)).engine.model().replica_requests().iter().sum();
    assert_eq!(reqs, 10 * 2 * 2 * 2);                                // client 2 × gateway 2 × mesh 2 tries per buyer
}
```

  `max_concurrent_ejections()` is a new `pub fn` on `FlashSale` that this task adds, for tests and the summary (the high-water mark).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_mesh`. Expected: FAIL.
- [ ] **Step 3: Implement** K13 and K14 per the Interfaces block. A gateway in front of a non-managed checkout routes to static replicas as an LB would. Hop retries are disabled for probes.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: KEDA on queue lag (gated on P2b's queue and worker boxes)

**Gate:** starts only after P2b's queue + worker tasks are approved. Until then it is the only P2d task that is not ready; Tasks 12–16 do not depend on it (no preset uses KEDA).

**Files:**
- Create: `sims/flashsale/model/src/k8s/keda.rs` (pure, tests inline), `sims/flashsale/model/tests/k8s_keda.rs`
- Modify:
  - `k8s/topo.rs` + `validate.rs`: role row `(deployment, manages, worker)`; `ScaleMetric::QueueLag` valid only when the scaled deployment manages a worker; a CPU metric is still allowed on worker deployments;
  - `k8s/autoscale.rs`: `KedaPoll { autoscaler }` and the HPA sync with external-metric samples;
  - `k8s/pods.rs`: pods of a worker deployment are P2b consumer instances (`set_desired` drives the worker's consumer count);
  - `sims/flashsale/ui/src/roles.ts`: one `ROLE_TABLE` row. Coordinate with Task 13 if that task has not run yet; otherwise append.

**Interfaces:**
- Consumes (P2b, mapped in Step 0): the worker's consumer replicas, the queue's partition count, and the consumer group's total lag.
- Produces:

```rust
pub(crate) fn activation(replicas: u32, lag: u64, activation_threshold: u64, idle_since_ns: Option<u64>, now: u64, cooldown_ns: u64, min: u32) -> Option<u32>  // Some(new) for 0→1 / →0
pub(crate) fn cap(max: u32, partitions: u32, allow_idle: bool) -> u32
```

- [ ] **Step 0:** Read P2b's landed queue/worker code and write the mapping (names, how a consumer instance is addressed, the lag accessor) under "Rulings needed: P2d-KEDA". If P2b's worker has no addressable consumer instances, report BLOCKED with the missing interface.
- [ ] **Step 1: Write the failing tests:**
  - **Inline:**
    - `assert_eq!(cap(40, 12, false), 12); assert_eq!(cap(40, 12, true), 40);`
    - `activation(0, 1, 0, None, t, cd, 0) == Some(1)`
    - `activation(3, 0, 0, Some(t0), t0 + cd, cd, 0) == Some(0)`
    - `activation(3, 0, 0, Some(t0), t0 + cd - 1, cd, 0) == None`
  - **`tests/k8s_keda.rs`** (a P2b queue + worker design with a deployment, using P2b's test builder):
    - `scales_from_zero_on_first_poll`: lag appears at t < 30 s, so the first `ScaleEvent` is `{t: 30 s, from: 0, to: 1}`;
    - `replicas_capped_at_partitions`: with 4 partitions and huge lag, max desired = 4; with `allow_idle_consumers` it reaches `max_replicas`;
    - `scales_to_zero_after_cooldown`: lag drains at T, so the event `to: 0` comes at the first poll ≥ T + 300 s.
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --lib k8s::keda && cargo test --locked -p failcraft-sim-flashsale --test k8s_keda`. Expected: FAIL.
- [ ] **Step 3: Implement** K15.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo test --locked -p failcraft-registry --test golden && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Presets, scenarios, story tests and Kubernetes goldens

**Files:**
- Create:
  - `testdata/flashsale/scenarios/k8s-steady.json`, `testdata/flashsale/scenarios/k8s-flash-spike.json`;
  - `testdata/flashsale/presets/{11-k8s-hpa-spike,12-k8s-rolling-headroom,13-k8s-sidecar-limit,14-k8s-replica-connections,15-k8s-deploy-smaller,16-k8s-liveness-db,17-k8s-retry-amplification}.json`;
  - `sims/flashsale/model/tests/k8s_stories.rs`;
  - `testdata/goldens/flashsale-k8s.json`.
- Modify:
  - `sims/flashsale/model/tests/common/mod.rs`: `pub fn k8s_preset_request(stem: &str) -> RunRequest`, using the table's scenario and duration.
  - `cli/internal/flashsale/design_test.go`: the new preset files break `TestListPresetsAndIDsOfKind`'s `len(ps) != 4`. Assert instead that the first four ids are the P2a presets and that numbers strictly ascend; P2b's presets 05–08 keep passing. Verify with `(cd cli && go test ./internal/flashsale/)`.

**Interfaces:**
- Consumes: every earlier task (not Task 11).
- Produces:
  - **Preset ids** (Go's `NN-slug` rule; 01–10 stay reserved for §7.2): exactly the seven file stems above.
  - **Golden cases** `preset-<stem>-seed42`, each `{schema_version:1, sim:"flashsale", engine:"exact", seed:"000000000000002a", duration_ms:<table>, params:{design:<preset>, scenario:<table>}, options:{bucket_ms:100, max_events:50000000}}`.

**Scenarios** (stock 1 000 000 with no per-user limit; double click 0; think 0; client timeout 2 000 ms; payment window 900 000):

| File | Buyers | Arrival | Client retry |
|---|---|---|---|
| `k8s-steady` | 86 400 | uniform 120 000 ms (720 rps) | `{1, none}` |
| `k8s-flash-spike` | 60 000 | uniform 60 000 ms (1 000 rps) | `{1, none}` |

**Base design** of every preset:

- **Boxes** `[buyers, lb (round_robin), checkout, pg, dep, …]`:
  - `checkout`: replicas R, threads 2, pool 2, `app_time` constant 8 ms, idempotency true, `per_user_limit_check` none, `db_timeout_ms` 2 000, retry `{1, none}`;
  - `pg`: read_committed, `max_connections` 300, cpu 8, `stmt_time` exp 300 µs, `commit_time` exp 1 ms, `conditional_update`;
  - `dep`: `cpu_request_millis` 1 000, `cpu_limit_millis` null, memory 256, startup `{scheduling constant 1 s, image_pull log_normal median 8 s σ 0.5, app_init constant 5 s}`, termination `{0, 30 000, 1 000}`, rollout none.
- **Links:** `buyers→lb`, `lb→checkout` (http), `checkout→pg` (stock_store), `dep→checkout` (manages).
- No payment box.

| Stem | Differences from base | Scenario | Duration | Story |
|---|---|---|---|---|
| 11-k8s-hpa-spike | R 4; `hpa` cpu 70 resource, 4..40 | k8s-flash-spike | 240 000 | shopify-bfcm-overprovisioning |
| 12-k8s-rolling-headroom | R 4; rollout rolling_update at 30 000, 25/25 | k8s-steady | 120 000 | github-deploy-headroom-aug-2026 |
| 13-k8s-sidecar-limit | R 4; `dep.cpu_request_millis` 2 000; `hpa` cpu 70 resource, 4..20; `mesh` `mesh(1, 0, 0, 0)` values; buyers retry `{3, none}` | k8s-steady | 120 000 | github-sidecar-limit-aug-2026 |
| 14-k8s-replica-connections | R 6; pool 10; `hpa` cpu 70 resource, 60..80 | k8s-steady | 60 000 | zalando-black-friday-replicas |
| 15-k8s-deploy-smaller | R 6; rollout at 30 000, 25/25, `set_replicas` 4 | k8s-steady | 120 000 | zalando-black-friday-replicas |
| 16-k8s-liveness-db | R 6; `probes` liveness database 0/10 000/1 000/3, readiness process 0/10 000/1 000/3, startup off; `chaos-1` stock_store latency at 20 000 for 40 000, add constant 2 s | k8s-steady | 150 000 | liveness-probes-are-dangerous |
| 17-k8s-retry-amplification | R 4; `gw` (timeout 3 000, retries 2, per-try 500, backoff none) between buyers and lb; `mesh` `mesh(64, 64, 2, 0)` values; buyers retry `{3, none}`; `chaos-1` stock_store latency at 20 000 for 30 000, add constant 1 s | k8s-steady | 90 000 | uber-retry-storms-2026 |

- [ ] **Step 1: Write the failing tests** `tests/k8s_stories.rs`. Each test runs a preset and a one-field variant built with `set_box`.

```rust
fn go(stem: &str, patch: &[(&str, &str, Value)]) -> Run { let mut req = k8s_preset_request(stem);
    for (id, ptr, v) in patch { set_box(&mut req.params["design"], id, ptr, v.clone()); } run(&req) }
fn bad(r: &Run, from_ns: u64, to_ns: u64) -> u64 { /* sum of buyers requests_total{outcome="error"|"timeout"} over buckets in [from, to) */ }
#[test] fn hpa_lags_a_spike_overprovisioning_does_not() {
    let hpa = go("11-k8s-hpa-spike", &[]); let fixed = go("11-k8s-hpa-spike", &[("checkout", "/replicas", json!(40)), ("hpa", "/min_replicas", json!(40))]);
    assert_eq!(k8s(&hpa).scale_events[0].t_ns, 15_000_000_000); assert!(bad(&hpa, 0, 60_000_000_000) > 10 * bad(&fixed, 0, 60_000_000_000).max(1));
}
#[test] fn rolling_update_at_high_utilisation_hurts() {
    let hot = go("12-k8s-rolling-headroom", &[]); let cool = go("12-k8s-rolling-headroom", &[("checkout", "/replicas", json!(8))]);
    assert!(bad(&hot, 30_000_000_000, 60_000_000_000) > bad(&hot, 0, 30_000_000_000));
    assert_eq!(bad(&cool, 30_000_000_000, 60_000_000_000), 0);
}
#[test] fn sidecar_limit_starves_while_cpu_hpa_stays_put() {
    let tight = go("13-k8s-sidecar-limit", &[]); let roomy = go("13-k8s-sidecar-limit", &[("mesh", "/sidecar/max_concurrency", json!(16))]);
    assert!(tight.counters[r#"mesh_overflow_total{box="mesh"}"#] > 0 && k8s(&tight).scale_events.is_empty());
    assert_eq!(roomy.counters.get(r#"mesh_overflow_total{box="mesh"}"#).copied().unwrap_or(0), 0);
    assert!(tight.counters[r#"retries_total{box="buyers"}"#] > 0);
}
#[test] fn sixty_replicas_exhaust_db_connections() {
    let many = go("14-k8s-replica-connections", &[]); let few = go("14-k8s-replica-connections", &[("hpa", "/min_replicas", json!(6))]);
    let tmc = |r: &Run| r.engine.model().outcome_counts().too_many_clients; assert!(tmc(&many) > 0); assert_eq!(tmc(&few), 0);
}
#[test] fn deploy_smaller_than_scaled_old_version() {
    assert_eq!(k8s(&go("15-k8s-deploy-smaller", &[])).deployments[0].min_ready_during_rollout, Some(3));
    let r = go("15-k8s-deploy-smaller", &[]); assert!(bad(&r, 30_000_000_000, 60_000_000_000) > bad(&r, 0, 30_000_000_000));
}
#[test] fn db_liveness_restart_storm_vs_process_check() {
    let storm = go("16-k8s-liveness-db", &[]); let calm = go("16-k8s-liveness-db", &[("probes", "/liveness/check", json!("process"))]);
    let t: Vec<u64> = pod_events(&storm, "restarted").iter().map(|e| e.0).collect();
    assert!(t.len() >= 6 && t[..6].iter().all(|&x| x == t[0])); assert_eq!(k8s(&calm).deployments[0].restarts, 0);
}
#[test] fn retries_amplify_server_load() {
    let on = go("17-k8s-retry-amplification", &[]);
    let off = go("17-k8s-retry-amplification", &[("gw", "/retry/retries", json!(0)), ("mesh", "/retry/retries", json!(0))]);
    let load = |r: &Run| r.engine.model().replica_requests().iter().sum::<u64>(); assert!(load(&on) > 2 * load(&off));
}
#[test] fn golden_requests_match_k8s_preset_files() { /* each flashsale-k8s.json case's params == preset file + its scenario */ }
#[test] #[ignore] fn write_k8s_golden_skeleton() { /* writes the 7 cases with name + request only, to_string_pretty + "\n" */ }
```

- [ ] **Step 2: Run** `cargo test --locked -p failcraft-sim-flashsale --test k8s_stories`. Expected: FAIL (files missing).
- [ ] **Step 3: Write** the 9 JSON files per the tables, then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/flashsale`.
  - **Tuning rule** if a story assertion fails: change only that scenario's `buyers.count`, in ±10% steps, at most 5 steps, and record the final value and the failing variant under "Rulings needed". Never change the assertion. If no count passes within 5 steps, report DONE_WITH_CONCERNS with the measured numbers.
- [ ] **Step 4: Goldens.**
  - Run `cargo test --locked -p failcraft-sim-flashsale --test k8s_stories -- --ignored write_k8s_golden_skeleton`, then `PATH=/opt/homebrew/bin:$PATH make goldens`.
  - Check that the hashes reproduce: `cp testdata/goldens/flashsale-k8s.json "${TMPDIR:-/tmp}/flashsale-k8s.first.json" && PATH=/opt/homebrew/bin:$PATH make goldens && cmp testdata/goldens/flashsale-k8s.json "${TMPDIR:-/tmp}/flashsale-k8s.first.json"`. Expected: no output.
  - Run `cargo test --locked -p failcraft-registry --test golden`. Expected: PASS.
  - `make goldens` rewrites only the result fields, so the pre-existing files must come out byte-identical. A changed hash in any old file is a P2d regression: fix it, never commit it.
- [ ] **Step 5: Run** `cargo test --locked -p failcraft-sim-flashsale && cargo clippy --locked -p failcraft-sim-flashsale --all-targets -- -D warnings && (cd cli && go test ./internal/flashsale/)`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: UI package: catalogue, hints, roles, validate mirror, presets, node lines

**Files:**
- Modify:
  - `sims/flashsale/ui/src/catalogue.ts`: `category` gains `"Kubernetes"`; seven entries.
  - `sims/flashsale/ui/src/hints.ts`: `BOX_HINTS` for the seven kinds, covering every field.
  - `sims/flashsale/ui/src/roles.ts`: 8 rows, labels for the 4 roles, `canConnect` duplicate-role messages.
  - `sims/flashsale/ui/src/validate.ts`: the Task 2 graph rules 1–12.
  - `sims/flashsale/ui/src/presets.ts`: 7 presets; `Preset.scenario?` and `Preset.duration_ms?`; `SCENARIOS` +2; `presetRequest` defaults to the preset's scenario and duration.
  - `boxDefaults`: if P2b's `testdata/flashsale/box-defaults.json` exists, add the seven kinds to it (it is then the single source), using the defaults of the first preset in which each kind appears. Otherwise `boxDefaults` searches every preset in order.
  - `sims/flashsale/ui/src/metrics.ts`: `nodeLines` for the 7 kinds; `podRows(dep, bucket)`; `metricIdsFor` adds pods / hpa ids.
  - `sims/flashsale/ui/src/results.ts`: `eventView` for `connection_reset`.
- Create: `sims/flashsale/ui/src/groups.ts` (exported via `index.ts`)
- Tests:
  - `sims/flashsale/ui/test/{catalogue,hints,roles,validate,presets,metrics}.test.ts`;
  - new `sims/flashsale/ui/test/groups.test.ts`;
  - `sims/flashsale/ui/test/validation-vectors.json` (+12 cases, one per Task 2 graph rule, plus `k8s-full-ok`).

**Interfaces:**
- Consumes: the generated TS types (Task 1); the presets/scenarios (Task 12); the engine (wasm) for the conformance and contract tests.
- Produces:

```ts
// groups.ts
export function deploymentOf(d: Design, checkoutId: string): string | null;          // the manages link's source
export function groupedCheckouts(d: Design): Map<string /*deployment*/, string /*checkout*/>;
export function resolveConnectTarget(d: Design, from: string, to: string): string;   // a grouped checkout → its deployment when only that role fits
// metrics.ts
export interface PodRow { slot: number; phase: "pending"|"starting"|"not_ready"|"ready"|"terminating"|"backoff"; cpuPct: number }
export function podRows(depId: string, bucket: BucketSnapshot | undefined, maxSlots: number): PodRow[];   // phase 0 (none) skipped
export const POD_PHASE: Record<number, PodRow["phase"] | null>;   // K2 codes
```

  - **Catalogue:**

    | Kind | Label | Icon |
    |---|---|---|
    | cluster | Cluster | N |
    | deployment | Deployment | D |
    | autoscaler | Autoscaler | A |
    | health_probes | Health probes | H |
    | gateway | Gateway | G |
    | service_mesh | Service mesh | M |
    | chaos | Chaos | ! |

    All have category `Kubernetes`. Only `cluster` is `single: true`.
  - **Hints:**
    - `unit: "ms"` on every `*_ms` field;
    - variantDefaults for `node_autoscaler` (karpenter `provision_time` uniform 45–90 s; cluster_autoscaler uniform 180–300 s; both `max_nodes` 10), `rollout.rolling_update` `{at_ms 30000, 25, 25, null}`, `metric.cpu` `{70, "resource"}`, `metric.queue_lag` `{10, 0, false, 30000, 300000}` and each `fault` variant;
    - help text marks Envoy defaults "Envoy default" and `endpoint_lag_ms` "illustrative".
  - **`nodeLines` (exact strings):**
    - autoscaler: `HPA cpu 70% · 4–40` (KEDA: `KEDA lag 10/pod · 0–40`), plus `desired N` from `hpa_desired` when there is a bucket, and `inert: no CPU request` (warn) when `hpa_inert` = 1;
    - health_probes: `liveness: database 10s/1s ×3` per enabled probe, or `no probes`;
    - service_mesh: `sidecar 64 conc · 2 retries`, plus `N overflow` (warn) from the counter;
    - cluster: `3 nodes · 4000m each`, plus `N pending` (warn);
    - chaos: `latency +2s → stock store @20s for 40s`, plus `ACTIVE` (fail tone) when `chaos_active` = 1;
    - gateway: `timeout 3000ms · 2 retries`;
    - deployment (when shown standalone): `manages nothing yet` (warn).
  - **A grouped checkout** gets, before its normal lines: `Deployment · R/D ready` (R = ready gauge, D = `pods_desired`; R/D falls back to `checkout.replicas` before the first bucket), then rows from `podRows` (rendered by Task 14).

- [ ] **Step 1: Write the failing tests:**
  - `catalogue.test.ts`: the existing "every engine box kind has catalogue metadata" now fails until the 7 entries exist. Add `expect(CATALOGUE.deployment).toEqual({ label: "Deployment", icon: "D", category: "Kubernetes", single: false })`.
  - `hints.test.ts`: the existing schema-walk test covers the new fields automatically. Add `expect(BOX_HINTS.deployment["termination.endpoint_lag_ms"].help).toMatch(/illustrative/i)`.
  - `validate.test.ts`: `expect(vectors.cases.length).toBe(26)`. Add `test("k8s rule messages start with the box id")` over the `chaos-absent-role` and `two-autoscalers` vectors.
  - `presets.test.ts`:
    - the existing `presetFiles` list gains the 7 stems;
    - `presetRequest("16-k8s-liveness-db")` has `duration_ms` 150000 and the `k8s-steady` scenario;
    - `presetRequest("01-naive-rmw")` is unchanged;
    - "every box kind's defaults validate" passes for all 12 kinds.
  - `groups.test.ts`:

```ts
const preset = PRESETS.find((p) => p.id === "16-k8s-liveness-db");
if (!preset) throw new Error("missing preset 16-k8s-liveness-db");   // a guard, not "!" (P2a-21)
const d = preset.design;
test("grouping", () => { expect(deploymentOf(d, "checkout")).toBe("dep"); expect([...groupedCheckouts(d)]).toEqual([["dep", "checkout"]]); });
test("connect to a grouped checkout lands on its deployment", () => {
  const bare = { ...d, boxes: [...d.boxes, { id: "hpa-1", kind: "autoscaler", ...boxDefaults("autoscaler") }] } as Design;
  expect(resolveConnectTarget(bare, "hpa-1", "checkout")).toBe("dep");
  expect(resolveConnectTarget(bare, "lb", "checkout")).toBe("checkout");
});
test("pod rows from gauges", () => {
  const bucket = { start_ns: 0, end_ns: 1e8, counters: {}, histograms: {}, gauges: {
    'pod_phase{box="dep",pod="0"}': 4, 'pod_cpu_pct{box="dep",pod="0"}': 64, 'pod_phase{box="dep",pod="1"}': 6, 'pod_phase{box="dep",pod="2"}': 0 } } as BucketSnapshot;
  expect(podRows("dep", bucket, 3)).toEqual([{ slot: 0, phase: "ready", cpuPct: 64 }, { slot: 1, phase: "backoff", cpuPct: 0 }]);
});
```

  - `metrics.test.ts`:
    - `nodeLines` for the `16-k8s-liveness-db` chaos box with no bucket = `[{ text: "latency +2s → stock store @20s for 40s", tone: "default" }]`;
    - with `chaos_active` = 1 the last line is `{ text: "ACTIVE", tone: "fail" }`.
  - `contract.test.ts`: add a `"16-k8s-liveness-db"` contract run that checks `metricIdsFor` gauges (`pods{…}`, `pod_phase{…}`) appear in the engine buckets and that `parseSummary(...).k8s.pod_events.length > 0`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH make wasm && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`. Expected: FAIL.
- [ ] **Step 3: Implement** per the Interfaces block. `validation-vectors.json` holds designs only; `conformance.test.ts` runs them through the Rust engine unchanged, so a TS/Rust disagreement fails there.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Workspace canvas: deployment group, pod rows, connect resolution

**Files:**
- Modify:
  - `apps/web/components/workspace/canvas/flow-model.ts`:
    - `toNodes` skips a deployment that manages a checkout and gives that checkout node `data.group = { deployment, rows, header }`;
    - `toEdges` re-points edges whose `to` is a grouped deployment onto the checkout node and drops the `manages` edge;
    - `connectEndNotice` and the connect handler use `resolveConnectTarget`.
  - `apps/web/components/workspace/canvas/smart-box-node.tsx`: group rendering per the mockup (`docs/mockups/workspace-v2.html` lines 266–271):
    - the icon is `D`;
    - the header is the checkout id, the meta line is `Deployment · R/D ready`;
    - one 36 px pod row per `PodRow` (label `pod-<slot>`, a CPU bar, the percent, amber when ≥ 90 or phase ≠ ready);
    - the node height grows with rows (max 6 rows, then `+N more`);
    - a header button `data-testid="group-header-<deployment>"` selects the deployment box.
  - `apps/web/components/workspace/canvas/canvas.tsx`: only if the connect handler lives there.
- Test: `apps/web/test/flow-model.test.ts`, `apps/web/test/canvas.test.tsx`, `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: `groupedCheckouts`, `resolveConnectTarget`, `podRows`, `CATALOGUE` (Task 13).
- Produces: `BoxNodeData.group?: { deployment: string; header: string; rows: PodRow[]; more: number }`.

- [ ] **Step 1: Write the failing tests:**
  - `flow-model.test.ts`:
    - a doc from preset `16-k8s-liveness-db`: `toNodes(...)` has no node with id `dep`, and the `checkout` node has `data.group.deployment === "dep"`;
    - `toEdges` has an edge `probes→checkout` and no `dep→checkout` edge;
    - `connectEndNotice(design, "hpa-1", "checkout", false)` is `null` for a fresh autoscaler.
  - `canvas.test.tsx`: rendering the grouped node shows `Deployment · 6/6 ready` and 6 `pod-` rows from a fixture bucket; clicking `group-header-dep` calls `select({ kind: "box", id: "dep" })`.
  - `e2e/workspace.spec.ts`: `test("k8s preset shows the deployment group and pods", …)`:
    1. go to `/sim/flashsale/#preset=16-k8s-liveness-db`;
    2. Run;
    3. wait for status `Done`;
    4. expect `getByTestId("node-checkout")` to contain `Deployment ·` and at least one `pod-0`;
    5. expect no `node-dep`;
    6. click `group-header-dep` and expect the inspector heading `dep`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test -- flow-model canvas`. Expected: FAIL.
- [ ] **Step 3: Implement** per the Interfaces block, with design tokens only (no new colours; `text-amber` / `bg-gray-100` as in the mockup). Rows come from the current playback bucket, as with other node lines.
- [ ] **Step 4: Verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck`.
  - Then run `PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec playwright test e2e/workspace.spec.ts e2e/a11y.spec.ts`. Expected: PASS on chromium, firefox and webkit, with axe clean.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: Content and site: presets list, story links, box Settings

**Files:**
- Modify:
  - `apps/web/lib/content/presets.ts`: 7 entries, `available: true`, titles and teaches below.
  - `apps/web/test/presets.test.ts`: the expected id list gets the 7; the first-four-available assertion becomes "the P2a four plus the seven k8s are available".
  - `apps/web/e2e/scenarios.spec.ts`: `toHaveCount(PRESETS.length)` (import `PRESETS`), and the test title becomes `"library lists every story and every preset"`.
  - `sims/flashsale/content/stories/{shopify-bfcm-overprovisioning,github-deploy-headroom-aug-2026,github-sidecar-limit-aug-2026,zalando-black-friday-replicas,liveness-probes-are-dangerous,uber-retry-storms-2026}.mdx`: frontmatter `presets` / `scenario` per the Task 12 table (Zalando lists both 14 and 15, with scenario `k8s-steady`).
    - Rewrite the "Reproduce it in Failcraft" section to name the preset and the one-field variant the story test uses.
    - Add no new facts; keep every other section byte-identical.
  - `sims/flashsale/content/stories/README.md`: the preset id comment lists 11–17.
  - `sims/flashsale/content/boxes/{cluster,deployment,autoscaler,health_probes,gateway,service_mesh,chaos}.mdx`: the "Settings" section replaces the `Planned:` line with the exact field names (README contract for available boxes) and their defaults/sources from K-decisions.
  - `sims/flashsale/content/boxes/README.md`: one line saying the P2d boxes now list exact fields.

**Interfaces:**
- Consumes: the preset ids and scenario ids (Task 12).
- Produces — the web `PRESETS` entries:

  | Id | Title | Teaches |
  |---|---|---|
  | `11-k8s-hpa-spike` | HPA versus a flash spike | Autoscaling lead time: metric window + 15 s loop + pod startup |
  | `12-k8s-rolling-headroom` | Rolling update at high utilisation | A 25% unavailable rollout removes headroom |
  | `13-k8s-sidecar-limit` | Sidecar concurrency limit | A limit the CPU autoscaler never sees |
  | `14-k8s-replica-connections` | Sixty replicas, one database | Connections multiply with replicas |
  | `15-k8s-deploy-smaller` | New version smaller than the scaled old one | A rollout that resets replicas shrinks capacity |
  | `16-k8s-liveness-db` | Liveness probe that checks the database | One DB hiccup restarts every pod |
  | `17-k8s-retry-amplification` | Retries at every hop | Gateway × mesh × client retries multiply load |

- [ ] **Step 1: Write the failing tests:**
  - Update `apps/web/test/presets.test.ts` as listed; it fails until `presets.ts` changes.
  - `apps/web/test/content-files.test.ts` already validates frontmatter against `PRESET_IDS`, so it passes only once the ids exist.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test -- presets content-files stories`. Expected: FAIL.
- [ ] **Step 3: Implement** the edits. Each story's links resolve through `workspaceHref` (all seven are available).
- [ ] **Step 4: Verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && (cd cli && go test ./internal/flashsale/) && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web sims/flashsale/content`.
  - Then run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec playwright test e2e/scenarios.spec.ts e2e/stories.spec.ts e2e/crawl.spec.ts e2e/docs.spec.ts`. Expected: PASS. The crawl finds every new deep link; docs pages render the new Settings.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 16: Performance smoke, docs, full CI

**Files:**
- Modify: `sims/flashsale/model/tests/perf.rs`, `CONTRIBUTING.md` (repo map: `sims/flashsale/model/src/k8s/`, `testdata/goldens/flashsale-k8s.json`; "adding a Kubernetes behaviour" points at the K-decisions in this plan)

**Interfaces:**
- Consumes: `k8s_preset_request` (Task 12).

- [ ] **Step 1: Write the test:**

```rust
#[test] #[ignore] fn heaviest_k8s_preset_under_three_seconds() {
    for stem in ["11-k8s-hpa-spike", "16-k8s-liveness-db"] { let req = k8s_preset_request(stem);
        let t = std::time::Instant::now(); let r = run(&req); let el = t.elapsed();
        println!("{stem}: {} events in {el:?}", r.summary.events_processed); assert!(el < std::time::Duration::from_secs(3), "{stem} {el:?}"); }
}
```

- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH make perf`. Expected: PASS for both P2a's test and this one. Record the timings in the report.
- [ ] **Step 3: Update** `CONTRIBUTING.md` as listed.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make ci` (fmt, clippy, schema-check, Rust + wasm + TS tests, typecheck, lint, e2e on 3 browsers). Expected: exit 0. Every golden replays in all browsers, including the 7 new ones. `gzip -c packages/engine-wasm/pkg/*.wasm | wc -c` < 1 500 000.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Parallel groups

There is one shared working tree. "Parallel-safe" means disjoint files **and** that neither task's commands compile or read under `--locked` anything the other is editing. P2b runs in the same Rust lane, so its tasks count as neighbours.

- **Wave A** (beside anything, P2b included): **Tasks 3 and 4**, which are pure new files, plus one `mod` line each in `k8s/mod.rs`.
  - Task 3 must create `k8s/mod.rs` and add `mod k8s;` to `lib.rs` if Task 2 has not; Task 2 then appends.
  - Run them one after the other (they share `k8s/mod.rs`). Their commands compile the sim crate, so do not run them while a P2b task has the sim crate in a broken RED state: the controller dispatches them between P2b tasks or after a P2b task's GREEN step.
- **Wave B:** **Task 1**, then **Task 2**.
  - Both edit `design.rs`/`validate.rs`, which P2b also edits.
  - Run each only while no P2b task is open on `schema/src/flashsale/*` or `validate.rs`, and regenerate the schema after P2b's last schema change has landed (`make schema` rewrites shared generated files).
- **Wave C** (strictly sequential: they share `model.rs`, `k8s/mod.rs`, `entities.rs` and `tests/common/mod.rs`): **Task 5 → Task 6 → Task 7 → Task 8 → Task 9 → Task 10**.
  - None may overlap a P2b task that edits `model.rs`, `entities.rs`, `postgres.rs`, `resources.rs` or `metrics.rs`.
  - The controller alternates P2b and P2d tasks on these files, or runs Wave C after P2b's model tasks finish (preferred: fewer Step 0 re-reads).
- **Wave D:** **Task 12** (after Task 10). It runs `make goldens`, which rewrites every golden's result fields, so no other task may run Rust tests during it, and it never overlaps P2b's Task 23 (P2b's own `make goldens` run).
- **Wave E** (in parallel with each other once Task 12 lands; disjoint paths, and neither builds the sim crate after `make wasm` at its start):
  - **Task 13** (`sims/flashsale/ui`), then **Task 14** (`apps/web/components/workspace`): sequential, since Task 14 consumes Task 13.
  - **Task 15** (`apps/web/lib/content`, content) beside Task 13. It shares no file with Task 13/14 except the web package's `build`/e2e output (`.next`/`out`), so its e2e step runs after Task 14's e2e step, never at the same time (P3a-10).
  - Watch for P3b: it is also planned to edit `apps/web/components/workspace/canvas/*`. Task 14 must not overlap a P3b canvas task.
- **Task 11** (KEDA): after P2b's queue + worker tasks and after Task 10. It may run beside Wave E (disjoint except one `roles.ts` row: if Task 13 is open, Task 11 waits).
- **Wave F:** **Task 16** last (`make ci` is workspace-wide).
- **Not parallel although their files look disjoint:**
  - Task 1 ∥ any task: Task 1 changes the schema crate everything compiles.
  - Task 12 ∥ Task 13: Task 13's `make wasm` and contract tests read Task 12's presets.
  - Anything ∥ Task 16.

## Self-review notes

**Spec coverage:**

| Spec item | Covered by |
|---|---|
| §7.3 Cluster / nodes: allocatable capacity, Pending pods, node autoscaling lead time (Karpenter ~45–90 s, CA 3–5 min) | K3; Tasks 4, 5 (`pending_pod_waits_for_provisioned_node_then_startup`) |
| §7.3 Deployment group: wraps a service box, replicas, requests/limits, rolling update 25% capacity dip, new RS smaller than HPA-scaled old, preStop drain | K2, K5–K8; Tasks 4, 5, 6; group drawing Task 14 |
| §7.3 Autoscaler: 15 s loop, 10% tolerance, max(+100%, +4)/step, 300 s scale-down window, unready = 0%, metric staleness, pod startup phases | K4, K9; Tasks 3, 9 |
| §7.3 KEDA on lag: partition ceiling, scale-from-zero cold start | K15; Task 11 (gated on P2b) |
| §7.3 Health probes: liveness checking DB → restart storm, 1 s timeout, no startup probe, CrashLoopBackOff 10 s→300 s | K10, K11; Tasks 4, 8 |
| §7.3 Gateway: routing, retries | K14; Task 10 |
| §7.3 Service mesh: retries, outlier ejection, connection-pool limits, sidecar concurrency limit | K13, K14; Task 10 (the pool limit is the sidecar `max_concurrency` / `max_pending`) |
| §7.3 Chaos: pod kill, latency/loss/reset, partitions | K12; Task 7 |
| §7.5 service metrics: CPU per pod, pods ready | K17; Tasks 5, 9; UI Tasks 13–14 |
| §7.6 stories: GitHub ×2, Zalando, Shopify BFCM, Uber, liveness | Task 12 presets + story tests; Task 15 links |
| §7.7 typed roles, role-checked links, faults target roles, k8s-only boxes model-only | K1, K12; Tasks 1, 2, 13. Real mode already labels them "simulation only" (Go `design.go`) |
| §8.4 determinism, pod lifecycle + HPA as state machines, common random numbers | Global Constraints; K16; golden gate in every task; `chaos_outside_run_keeps_result_hash` |
| §8.5 schema → JSON Schema + TS | Task 1 |

**Type consistency** (checked by name across tasks):

- `K8sTopo`, `DepTopo`, `GwTopo`, `max_pods`, `Target::{Pods, Gateway}`
- `K8sState`, `K8sEvent`
- `PodSample`, `recommend`, `recommend_average`, `Stabilizer`, `decide`, `rate_limit`, `SYNC_NS`
- `Nodes`, `nodes_needed`, `backoff_delay_ns`, `BACKOFF_RESET_NS`
- `RsCounts`, `Step`, `bounds`, `reconcile`
- `LinkHop`, `LinkVerdict`, `link_verdict`
- `kill_pod`, `KillReason`, `set_desired`, `pick_endpoint`, `Db::kill_txn`, `Gate::close`, `Pool::close_all`
- `K8sSummary`, `DeploymentOutcome`, `ScaleEvent`, `PodEvent`, `PodEventKind`
- Test helpers:
  - Task 5: `with_deployment`, `with_cluster`, `push_box`, `push_link`, `k8s`, `pod_events`, `gauge_at`
  - Task 6: `with_rollout`, `set_box`
  - Task 7: `with_chaos`
  - Task 8: `probe`, `probe_off`, `with_probes`
  - Task 9: `with_autoscaler`, `cpu_metric`
  - Task 10: `mesh`, `with_mesh`, `with_gateway`
  - Task 12: `k8s_preset_request`
- `tiny()` box order is `[buyers, checkout, pg]`, and helpers append (`dep` is index 3 after `with_deployment`). Tests address k8s boxes by id through `set_box`, except Task 5's direct index paths, which follow that order.

**Rulings to surface** (record as P2d-1… when the controller accepts them):

1. **Pre-warmed initial pods** (Ready at t = 0, K2).
2. **Endpoint lag lives on the deployment** and is illustrative (K7).
3. **One experiment per chaos box** (no arrays, because the inspector has no array editor).
4. **The mesh retries on the inbound side** of the meshed deployment (K13).
5. **Probes are `Attempt`s** with a `PROBE` buyer marker (K10).
6. **The kill scan is O(attempts)** (ponytail, K7).
7. **No node scale-down**; FIFO cores stand in for CFS (ponytail, K3/K5).
8. **Preset ids 11–17** follow the Go `NN-slug` rule.
9. **Task 11 is gated on P2b**, and its assumed P2b interface is reconciled in its Step 0.
10. **Tasks 3–8 relax clippy dead-code**, and Task 9 onward is strict (P2a-16 precedent).
11. **Chaos types are named `ChaosTarget` / `ChaosFault`**, because P2b's `Scenario.faults` already takes `Fault`. Chaos targets are a dedicated enum, not P2b's `Role`: `checkout` names pods, and no link role does.
12. **The Go preset-count test is fixed in Task 12**, where the preset files land, so `go test` never goes red between tasks.
