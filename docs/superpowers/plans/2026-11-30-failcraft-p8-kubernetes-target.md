# Failcraft P8: Kubernetes Target — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `failcraft up flashsale --target k8s` runs a design on a kind cluster that the CLI creates and owns, and `failcraft run` / `failcraft ui` work on it exactly as they do on Docker. This includes the Kubernetes behaviours from spec §7.3: HPA with metrics-server, probes, rolling updates, Envoy Gateway, KEDA, Argo Rollouts, Chaos Mesh, Istio ambient, CloudNativePG and Strimzi. The CLI never touches any other cluster.

**Architecture:**

- **Safety core (`cli/internal/kube`).** This is the only package that may build a Kubernetes client. `kube.Open` reads one kubeconfig file, `<FAILCRAFT_HOME>/kube/<cluster>.kubeconfig`, and checks it against the live kind cluster of the same name. It refuses anything else. It unsets an inherited `KUBECONFIG` and never reads `~/.kube`.
- **Cluster lifecycle (`internal/kube/kind`).** It uses the kind Go library over local Docker, always with an explicit kubeconfig path. Cluster names must start with `failcraft-`.
- **Rendering.** It reuses P6a's flow: the design becomes target-neutral `[]stack.Service` (new Kubernetes fields, so the Docker output does not change). `internal/kube/render` turns those into typed manifests, then into an in-memory Helm chart. The Helm v4 SDK installs that chart as release `<project>` in namespace `<project>`. Add-ons are pinned upstream charts (`internal/addons`) installed through the same SDK.
- **Access from the host** (the generator runs outside the cluster, §8.7):
  - Buyer traffic goes to a NodePort (30080) that the kind cluster maps onto `127.0.0.1:<port>`.
  - Per-pod admin calls (metric drains, resets, fakepay snapshots, the Toxiproxy API) go through the API-server proxy.
  - Postgres traffic (migrations, reset, snapshot) goes through a client-go port-forward.
- **Shared code.** Migrations, checks, the generator, the collector and Toxiproxy faults are P6a's code, reused (P6a D10).

**Tech stack:**

| Area | Tools |
| --- | --- |
| Go (new modules, `cli/` only) | `k8s.io/client-go`, `k8s.io/api`, `k8s.io/apimachinery` (the versions Helm v4 resolves to) · `sigs.k8s.io/kind` v0.33.x (library) · `helm.sh/helm/v4` (SDK) · `sigs.k8s.io/yaml`. Already present: go-containerregistry (for OCI chart pulls) and pgx v5. |
| Cluster | kind v0.33 default node image (digest-pinned by the kind library) · cgroup v2 Docker |
| Add-ons (pinned charts) | metrics-server · Envoy Gateway 1.10.x · KEDA 2.21.x · Argo Rollouts (app v1.10) · Chaos Mesh 2.8.x · Istio ambient (base, istiod, istio-cni, ztunnel; latest stable) · CloudNativePG (latest) · Strimzi (latest, KRaft) |
| Tests | client-go `kubernetes/fake` and `dynamic/fake` · Helm memory storage driver plus `kubefake.PrintingKubeClient` · go-containerregistry `pkg/registry` (in-memory OCI) · `httptest` |

- **Library versions:** the latest stable release at execution time, except where pinned above (spec §16). T1 records all of them in `cli/go.mod`.
- **Chart versions:** pinned in `cli/internal/addons/addons.json` by `cmd/pin-charts`.
- **Current API docs:** before writing code against client-go, kind, Helm v4 or any add-on CRD, fetch its current docs with the `ctx7` CLI. If a field named here differs from the docs, use the documented field and note it under "Rulings needed".

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md), mainly §6.3 (targets), §7.3 (Kubernetes boxes), §7.7 (Kubernetes-only boxes), §8.7 (Local Kubernetes, preflight, faults, laptop profiles), §9 (kind CI job) and §10 (context guard).

**Related plans:** [roadmap](2026-11-29-failcraft-roadmap.md) (P8 row) and [P6a](2026-11-29-failcraft-p6a-real-mode-core.md) (D1–D12 and rulings P6a-1…32 in `.superpowers/sdd/2026-11-29-failcraft-p6a-real-mode-core/progress.md`). P6a is authoritative for every CLI name this plan reuses. P2d, P2b, P6b and P6c contracts are assumed (see "Assumed contracts").

## Global Constraints

- **KUBERNETES SAFETY (HARD; the owner is logged into company gcloud and Kubernetes):**
  - The CLI creates and uses **only its own kind cluster**. The name matches `^failcraft-[a-z0-9]([a-z0-9-]{0,30}[a-z0-9])?$`, and the cluster has a **dedicated kubeconfig file** at `<FAILCRAFT_HOME>/kube/<cluster>.kubeconfig` (directory 0700, file 0600).
  - The CLI never uses `~/.kube`, the current context, or an inherited `KUBECONFIG`: `kube.Isolate()` unsets it before any Kubernetes work.
  - It refuses (exit 2) every context except `kind-<cluster>` for a `failcraft-` cluster that the local kind provider reports. There is **no bring-your-own cluster and no override flag** (deviation K3).
  - Only `cli/internal/kube` (non-test files) may import `k8s.io/client-go/tools/clientcmd`. The CLI never execs `kubectl`, `helm`, `kind`, `k3d`, `minikube` or `gcloud`; kind and Helm are linked in as libraries. `TestNoAmbientKubeAccess` (Task 1) enforces both rules over the whole `cli/` tree.
  - **Unit tests use fakes only:** client-go `kubernetes/fake` and `dynamic/fake`, the Helm memory driver with `kubefake.PrintingKubeClient`, and a fake kind `Provider`. No envtest, no API server binaries, no cluster.
  - **Live-cluster tests** carry `//go:build k8s` and skip unless `FAILCRAFT_K8S_IT=1`. Every one starts with `k8sit.Setup(t)` (Task 2), which uses a temporary `FAILCRAFT_HOME`, a poison `KUBECONFIG`, and a `failcraft-it-<6 hex>` cluster that is deleted in cleanup.
  - **Implementer agents never run `kubectl`, `helm`, `kind`, `k3d`, `minikube`, `gcloud`, `failcraft up --target k8s`, `make k8s-it` or `go test -tags k8s`.** They compile-check tagged code with `make go-vet-k8s` only. The single exception is the guarded harness `make k8s-it`, and only when the controller's dispatch states that the owner approved a live run. Agents never read or modify `~/.kube/`, `~/.config/gcloud/` or `KUBECONFIG`. If a step seems to need a live cluster, stop and report BLOCKED.
- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Commands:** prefix every JS command, and every `make` target that calls pnpm, with `PATH=/opt/homebrew/bin:$PATH` (Node 26). Go code is written test-first, run with `-race`, and must keep `golangci-lint` clean. An RTK hook may rewrite a plain `pnpm lint`; use `make` targets.
- **Licence and images:** "Default container images must have OSI-approved licences … Never use Bitnami images … or LocalStack" (§5).
  - Our own workloads use digest-pinned refs from `images.json` (§8.7).
  - Add-on charts are pinned by tarball sha256 (deviation K6).
  - Every new Go module must be OSI-licensed. client-go, kind and Helm are Apache-2.0.
- **Determinism and goldens:** P8 changes no engine code. Task 7's schema addition is optional and skipped when empty, so goldens stay unchanged. Check this with `cargo test --locked -p failcraft-registry --test golden`, which compares and never rewrites. Goldens change only with a documented reason and an engine-version ruling (P6a-27). No P8 task runs `make goldens`; a task whose change would alter a golden stops and reports.
- **Other P6a rules that still hold:**
  - No telemetry.
  - Exit codes per D11; a guard or preflight refusal is exit 2.
  - Run processes with argv lists only, and use parameterized SQL.
  - Secrets live in 0600 files and in Kubernetes `Secret` objects, never in pod specs.
  - Services run as non-root with dropped capabilities.
  - Follow the `code-security` skill (`command-injection`, `path-traversal`, `secrets`, `ssrf`, `docker`).
- **`go.mod` ownership:** only Task 1 edits `cli/go.mod` and `cli/go.sum`, adding every P8 module at once. A later task that needs another module stops and reports. `services/go.mod` is not changed.
- **Shared root files** (`Makefile`, `.gitignore`, `CONTRIBUTING.md`, `README.md`, `.github/workflows/*`, `go.work`): re-read right before editing, make minimal targeted edits, never rewrite the whole file.
- **Formatting:** the golangci-lint formatters for Go. For Rust, `cargo fmt -p failcraft-schema`. Biome for TS changes.

## Review Focus

1. **Ambient credentials.** Trigger: `KUBECONFIG` points at a company cluster, the current context in `~/.kube/config` is a GKE cluster, or our own kubeconfig file was edited to point elsewhere (a remote server, a loopback tunnel to another cluster, an `exec` auth plugin). Expected: refuse with exit 2 before any network call, and never write either file. Tests: `TestOpenIgnoresAmbientKubeconfig`, `TestCheckRefuses`, `TestOpenRefusesTamperedFile` and `TestOpenRefusesLoopbackImpostor` (Task 1); `TestNoAmbientKubeAccess` (Task 1); `TestK8sNeverTouchesAmbientConfig` (Task 10).
2. **Someone else's kind clusters.** Trigger: the user already has kind clusters named `kind`, `dev` or `failcraft`. Expected: they are never opened, reused or deleted, including by `down --purge` and by a `FAILCRAFT_PROJECT` override. Tests: `TestEnsureRefusesForeignNames` and `TestDeleteOnlyOwnClusters` (Task 2); `TestUpK8sRefusesBadProjectName` (Task 8).
3. **Pods coming and going during a run** (HPA scale-out, a rollout, a pod kill). Expected: the collector follows the live replica set, counts nothing twice and does not fail the run; faults restore scale, cordons and chaos objects. Tests: `TestCollectorFollowsReplicaChanges` (Task 9); `TestCleanupRemovesChaosObjects` (Task 16).
4. **A partial `up`** (Ctrl-C after the cluster exists, or during add-on installs). Expected: running `up` again converges (same cluster, same entry port, Helm upgrade), and `down --purge` works without a state file. Tests: `TestUpK8sReusesEntryPort` and `TestDownK8sWithoutState` (Task 8); `TestApplyInstallsThenUpgrades` (Task 3).
5. **A laptop too small for the profile or add-ons.** Expected: refuse before anything is created, naming the numbers. Tests: `TestKubeCountsAddonsAndNodes` and `TestKubeRefusesMeshOnLean` (Task 6); `TestUpK8sPreflightRefusal` (Task 8).

Also pinned: a tampered chart download (`TestFetchVerifiesDigest`, Task 3), and passwords never appearing in pod specs (`TestSecretsAreNotInlined`, Task 4).

---

## Planner decisions

- **K1. Isolation by construction.**
  - `kube.Open(ctx, home, cluster, namespace, live)` is the only way to get a client. It takes these steps:
    1. `Isolate()`.
    2. Check the cluster name.
    3. Check the path: it must be exactly `<home>/kube/<cluster>.kubeconfig`, and is refused if it resolves under `$HOME/.kube`.
    4. Read the file and run `clientcmd.Load`.
    5. Run `Check` (exactly one context, `kind-<cluster>`; server `https://` on 127.0.0.1, localhost or ::1; client-certificate auth only, with no `exec`, auth-provider, token, basic auth or impersonation).
    6. Compare server URL and CA with `live(cluster)`: kind's own kubeconfig for that cluster, read from its Docker container. This catches a loopback tunnel to someone else's cluster.
    7. Build the client with `clientcmd.NewNonInteractiveClientConfig(cfg, ctx, overrides, nil)`. The nil loader means no environment and no default paths.
  - Helm gets a `RESTClientGetter` built from the same in-memory config.
- **K2. kind, Helm and client-go are linked in as libraries** (spec §8.7: "nothing extra to install"). Nothing is exec'd except `docker image save`, which goes through P6a's `docker.Client`.
- **K3. No bring-your-own clusters (deviation from §6.3 and §8.7; owner safety directive).** The spec allows k3d, OrbStack and other local clusters with a "recognisably local" guard and a typed-confirmation override. P8 refuses them all. `--kube-context` does not exist. *Ruling candidate.*
- **K4. Host access without cloud-provider-kind (deviation from §8.7).** cloud-provider-kind runs as a privileged host process (sudo on macOS and WSL2). Instead:
  - At creation, the cluster maps `127.0.0.1:<EntryPort>` to node port 30080. `EntryPort` is a free port picked at creation and stored in state.
  - The entry box's Service (the load balancer, or the Envoy Gateway proxy) is NodePort 30080.
  - Admin HTTP goes through the API-server proxy, and Postgres through port-forward.
  - The box doc already says "The CLI default is port-forward or NodePort". *Ruling candidate.*
- **K5. Rendering.**
  - `flashsale.Services(d, RenderOptions{Target: "k8s", Namespace: ns})` returns `[]stack.Service`:
    - checkout is **one** service with `Replicas: n` (not `checkout-1..n`) and `PodName: true`;
    - nginx reaches the pods through a headless Service using the `resolve` upstream parameter (open-source nginx ≥ 1.27.3);
    - the Toxiproxy Service carries the proxy ports, so `fc-toxiproxy:15432` resolves as it does in Compose.
  - `render.Render` produces typed objects, and `render.Chart` turns them into a chart whose templates are the literal YAML with every `{{` escaped.
  - `DependsOn` is ignored on Kubernetes. Readiness probes plus the `up` sequence (Postgres → migrate → wait for all) give the ordering instead.
  - The rendered YAML is written to `stacks/<sim>/manifests.yaml` (0600) for inspection.
- **K6. Add-on supply chain (deviation from §8.7 "images pinned by digest").**
  - Each chart is pinned by the sha256 of its `.tgz`, from an `https://` URL or an `oci://…@sha256:` reference. Values are pinned in the catalogue.
  - Images inside the chart are fixed by that chart digest, by tag, rather than pinned by image digest. `pin-charts` records them so tests can reject Bitnami images.
  - *Ruling candidate.*
- **K7. Add-ons:**
  - Always installed (§8.7): `metrics-server` and `envoy-gateway`.
  - Installed only when the design needs them: `argo-rollouts`, `keda`, `chaos-mesh`, `istio-base`/`istiod`/`istio-cni`/`ztunnel`, `cloudnative-pg` and `strimzi`, chosen by `flashsale.AddonsFor(d)`.
- **K8. Data:**
  - A single Postgres runs as a StatefulSet with a 1 GiB PVC on kind's default `standard` StorageClass.
  - CloudNativePG is used only when the postgres box asks for replicas (assumption KB1).
  - Migrations reuse P6a D10: `a.migrate(ctx, flashsale.SuperDSN(<port-forwarded host:port>, PGSuper), PGApp)`.
- **K9. Replica RNG.** A checkout pod has no replica index. With config `replica: 0` and `FAILCRAFT_POD_NAME` set from the downward API, checkout seeds PCG with FNV-1a-64 of the pod name (Task 5).
- **K10. Faults on Kubernetes:**
  - Toxiproxy `latency` and `down` work unchanged.
  - `kill` and `restart` delete pods.
  - New kinds: `scale`, `cordon` and `deploy` (Kubernetes API), plus `pause`, `loss` and `partition` (Chaos Mesh CRs; these need the chaos box with engine `chaos_mesh`).
  - On Docker the new kinds are refused with "needs --target k8s".
- **K11. Lifecycle:**
  - `down` uninstalls the release and keeps the cluster and the PVCs, so data survives, as Compose volumes do.
  - `down --purge` deletes the kind cluster, its kubeconfig and the state. It works without a state file when kind reports the `failcraft-<sim>` cluster.
  - `prune` is unchanged.
- **K12. Profiles** (§8.7):
  - `--profile lean` (default) is one control-plane node. Its estimate is `LeanNodesMiB = 700`.
  - `--profile full` is one control-plane node plus two workers. Its estimate is `FullNodesMiB = 1500` (research: "3-node kind ~1–1.5 GB").
  - The service mesh needs `full`.
- **K13. Run file:** `Environment.kubernetes` (Task 7) records the kind version, node image, server version, node count, profile and add-on chart versions. `Environment.target` is `"k8s"`.

## Assumed contracts

| # | Assumption | Status on 2026-11-30 | Used by | If it does not hold |
| --- | --- | --- | --- | --- |
| KA1 | P6a is complete (Tasks 15–17). These names are as landed: `stack.Service`, `stack.State`, `stack.Home`, `stack.ProjectName`, `flashsale.Services`/`RenderOptions`/`Design`/`Unsupported`/`Migrate`/`SuperDSN`/`IsAuthError`, `run.Deps`/`Endpoints`/`CollectorConfig`, `faults.Fault`/`Executor`/`Toxiproxy{Base, HTTP}`/`TargetsFor`/`Validate`, `preflight.Facts`/`Evaluate`/`HeadroomMiB`, `docker.Client`, `app` seams `migrate` and `engine`, `exitError` | Tasks 1–14 landed; 15–17 pending | all | Step 0 of each task re-reads the named files and adapts call sites only |
| KA2 | P6b runs before P8 or between P8 tasks; it never runs beside a P8 task that edits `cmd/failcraft/{up,run,down,ui}.go`, `internal/faults` or `internal/run`. If P6b has moved faults to `Scenario.faults` (P2c), Task 16 extends that type instead of `faults.Fault` | P6b being planned | 8, 9, 16 | Task 16 Step 0 picks whichever type is live |
| KD1 | **→ P2d.** The design carries these Kubernetes knobs, reachable from the checkout box. Field paths are P2d's choice; only `flashsale.KubeOf`/`ClusterOf`/`GatewayOf`/`MeshOf`/`ChaosOf` read them. The knobs: group {`replicas`, `requests{cpu_milli, mem_mib}`, `limits{cpu_milli, mem_mib}`, `rollout{strategy: rolling\|canary\|blue_green, max_surge_pct=25, max_unavailable_pct=25, steps[{weight_pct, pause_ms}], drain_ms}`}; autoscaler {`kind: hpa\|keda`, `min`, `max`, `cpu_target_pct`, `lag_threshold=10`, `allow_idle_consumers=false`}; health_probes {`liveness`/`readiness`/`startup`: {`enabled`, `checks: process\|db`, `period_s=10`, `timeout_s=1`, `failure_threshold=3`}}; cluster {`nodes`, `cpu_milli_per_node`, `mem_mib_per_node`}; gateway {`retry{attempts, codes[], backoff_ms}`, `timeout_ms`}; service_mesh {`retries`, `per_try_timeout_ms`, `consecutive_5xx`, `interval_ms`, `base_ejection_ms`, `max_connections`, `max_pending_requests`, `max_requests_per_connection`, `concurrency`}; chaos {`engine: toxiproxy\|chaos_mesh`} | P2d being planned | 11–17 | Wave B waits for P2d; Task 11 Step 0 reconciles the paths |
| KD2 | **→ P2d.** Model metric IDs for groups: gauges `pods_ready{box}`, `pods_desired{box}` and `cpu_milli{box}` (average per ready pod); counter `pod_restarts_total{box}` | P2d being planned | 13 | Task 13 renames to P2d's IDs (one table) |
| KD3 | **→ P2d.** At least one preset or scenario exercises the autoscaler and probes (for the parity test and the live tests) | P2d being planned | 13 | Tests build the design by patching preset 01 |
| KB1 | **→ P2b.** The postgres box has a replica count (`read_replicas: u32`, default 0) | P2b being planned | 18 | Task 18 waits |
| KB2 | **→ P2b, P6c.** A Kafka queue box (`partitions`) and the P6c Go worker (`/worker` in `failcraft-services`), with its consumer group and topic in its `FAILCRAFT_CONFIG` | P2b and P6c being planned | 19 | Task 19 waits |

## Scope

- **In:** everything in the roadmap P8 row, for the presets that run for real (P6a: 1–4; P6c adds 5–10 on the same renderer), plus the spec's kind CI job.
- **Not in P8:**
  - BYO clusters (K3).
  - Node autoscalers. They stay model-only; the cluster box becomes a ResourceQuota (§7.3).
  - The Java runtime (later).
  - A `failcraft export --chart` command. YAGNI: `manifests.yaml` is already written.
  - UI changes. The run file displays as it is; `environment.kubernetes` is optional.

## Parallel groups

Task numbers are sequence ids. A group's tasks run at the same time when its "with" column allows; each group starts when the previous one is done.

| Group | Tasks | Runs with | Starts when |
| --- | --- | --- | --- |
| **S** (any time) | 5 (services module) | anything not editing `services/internal/checkout` (P6b and P6c tasks) | now |
| **A1** | 1 (adds every Go module) | S | P6a is complete and no P6b task is open on `cli/` |
| **A2** | 2 ∥ 3 ∥ 4 ∥ 6 ∥ 7 | each other, S | Task 1 is done. Task 7 also needs no Rust-lane task editing `schema/` or running `make schema` |
| **A3** | 8 → 9 → 10 | S | A2 is done |
| **B** | 11 → 12 → 13 → 14 → 15 → 16 → 17 | Rust and Web lanes | A3 is done and P2d is complete (KD1–KD3), with its WASI engine rebuilt by `make cli-wasm` |
| **C** | 18 → 19 | Rust and Web lanes | B is done; P2b complete for 18; P2b and P6c complete for 19 |

Rules for parallel tasks in the same `cli` module:

- Group A2's tasks own disjoint packages:

  | Task | Packages |
  | --- | --- |
  | 2 | `internal/kube/kind`, `internal/kube/k8sit`, `internal/docker` |
  | 3 | `internal/kube/helm`, `internal/addons`, `cmd/pin-charts` |
  | 4 | `internal/stack`, `internal/kube/render`, `internal/flashsale` |
  | 6 | `internal/preflight` |
  | 7 | `schema/`, `packages/schema-ts`, `internal/engine` |

- Each task runs **package-scoped** commands only (`go test -race ./internal/<pkg>/...`, `golangci-lint run ./internal/<pkg>/...`).
- The module-wide `make go-test go-lint go-vet-k8s` runs once at the join: by the controller after A2, and in Step 4 of Tasks 8–19.
- Only Task 2 edits the `Makefile` in A2, and only Task 1 edits `go.mod`/`go.sum`.

## File map

```
cli/go.mod cli/go.sum                                  # Task 1 only
cli/internal/kube/       paths.go guard.go cluster.go access.go getter.go deps.go (+ _test.go, static_test.go)
cli/internal/kube/kind/  kind.go config.go (+ tests; kind_k8s_test.go)
cli/internal/kube/k8sit/ k8sit.go                      # //go:build k8s
cli/internal/kube/helm/  helm.go (+ tests)
cli/internal/kube/render/ render.go chart.go workloads.go gateway.go rollouts.go mesh.go cnpg.go strimzi.go testdata/preset1.golden.yaml
cli/internal/addons/     addons.json addons.go fetch.go (+ tests)
cli/cmd/pin-charts/      main.go
cli/internal/stack/      service.go state.go compose.go          # modified
cli/internal/flashsale/  render.go nginx.go design.go kube.go testdata/k8s/*.json   # modified / new
cli/internal/preflight/  kube.go (+ test)
cli/internal/docker/     docker.go                    # + ImageSave, Info.CgroupVersion
cli/internal/run/        collector.go run.go           # dynamic replicas, kube gauges
cli/internal/faults/     faults.go kube.go chaos.go    # Kubernetes and Chaos Mesh kinds
cli/internal/engine/     types.go                      # Environment.Kubernetes
cli/cmd/failcraft/       kube.go up.go down.go run.go ui.go doctor.go app.go (+ kube_test.go)
cli/e2e/                 k8s_test.go                   # //go:build k8s
services/internal/checkout/ config.go server.go; services/cmd/checkout/main.go
schema/src/run_file.rs  packages/schema-ts/src/index.ts  (+ generated)
Makefile  .gitignore  CONTRIBUTING.md  README.md  .github/workflows/k8s.yml
```

---

### Task 1: Kubernetes safety core and cluster access

**Group A1.** No cluster. This is the gate every later task relies on.

**Files:**
- Create: `cli/internal/kube/{paths.go,guard.go,cluster.go,access.go,getter.go,deps.go}`, `cli/internal/kube/{guard_test.go,cluster_test.go,access_test.go,static_test.go}`
- Modify: `cli/go.mod`, `cli/go.sum`

**Interfaces:**
- Consumes: `stack.Home()` (P6a).
- Produces:

```go
package kube
const Prefix = "failcraft-"
var ErrRefused = errors.New("refused")                  // every guard error wraps it; callers map it to exit 2
func ValidateName(cluster string) error                 // ^failcraft-[a-z0-9]([a-z0-9-]{0,30}[a-z0-9])?$
func ContextName(cluster string) string                 // "kind-" + cluster
func KubeconfigPath(home, cluster string) (string, error) // <home>/kube/<cluster>.kubeconfig; mkdir 0700; ErrRefused if the resolved dir is under os.UserHomeDir()/.kube
func Isolate()                                          // os.Unsetenv("KUBECONFIG")
func Check(cfg *clientcmdapi.Config, cluster string) error
type LiveKubeconfig func(cluster string) ([]byte, error) // kind's own view of the cluster (Task 2: Manager.Live)
type Cluster struct {
    Name, Namespace, Kubeconfig string
    REST    *rest.Config
    Client  kubernetes.Interface
    Dynamic dynamic.Interface
    HTTP    *http.Client          // rest.HTTPClientFor(REST): client-cert auth to the API server
    APIBase string                // REST.Host, e.g. "https://127.0.0.1:53123"
}
func Open(ctx context.Context, home, cluster, namespace string, live LiveKubeconfig) (*Cluster, error)
func (c *Cluster) RESTClientGetter() genericclioptions.RESTClientGetter // in-memory config; ToRawKubeConfigLoader uses a nil loader
func (c *Cluster) PodProxyURL(pod string, port int) string             // APIBase+"/api/v1/namespaces/<ns>/pods/<pod>:<port>/proxy"
func (c *Cluster) ServiceProxyURL(svc string, port int) string         // …/services/<svc>:<port>/proxy
func (c *Cluster) ReadyPods(ctx context.Context, selector string) ([]string, error) // Running, Ready=True, no DeletionTimestamp; sorted
func (c *Cluster) WaitReady(ctx context.Context, timeout time.Duration, progress io.Writer, workloads ...string) error
func (c *Cluster) PortForward(ctx context.Context, pod string, port int) (hostport string, stop func(), err error) // SPDY, 127.0.0.1:0
```

- `Check` rules, each with its own message, all wrapping `ErrRefused`:
  - exactly one context, cluster and user;
  - `current-context` equals `ContextName(cluster)`, and that context's cluster and user exist;
  - the server scheme is `https` and its host is `127.0.0.1`, `localhost` or `::1`;
  - the user has client-certificate and key data, and none of `Exec`, `AuthProvider`, `Token`, `TokenFile`, `Username`, `Password` or `Impersonate`.
- The message template is `refusing Kubernetes context %q: failcraft only uses its own kind cluster (failcraft-*) through %s: <reason>`.
- `Open` order: `Isolate` → `ValidateName` → `KubeconfigPath` → read the file and `chmod 0600` it → `clientcmd.Load` → `Check` → `live(cluster)` must succeed, and its server and CA data must equal the file's (otherwise ErrRefused "does not match the kind cluster") → `NewNonInteractiveClientConfig(cfg, ContextName(cluster), &ConfigOverrides{}, nil).ClientConfig()` → QPS 50, Burst 100 → `Discovery().ServerVersion()` within 10 s.
- `WaitReady` covers each named workload, or with no names every Deployment and StatefulSet in the namespace (Task 15 adds Rollouts). A workload is ready when `observedGeneration ≥ generation` and `readyReplicas == spec.replicas` (spec.replicas nil counts as 1). It polls every 1 s. On timeout it errors with `not ready after <t>: deployment/checkout 1/3, statefulset/pg 0/1`.
- `deps.go` blank-imports `sigs.k8s.io/kind/pkg/cluster`, `helm.sh/helm/v4/pkg/action` and `sigs.k8s.io/yaml`, so `go mod tidy` keeps them for Tasks 2–3. Tasks 2 and 3 each delete their own line.

- [ ] **Step 1: Write the failing tests**

```go
// guard_test.go — kindConfig(name, server) builds a valid kind-shaped *clientcmdapi.Config with generated cert data
func TestValidateName(t *testing.T)            // ok: "failcraft-flashsale", "failcraft-it-a1b2c3"; ErrRefused: "kind", "dev", "failcraft", "failcraft-", "failcraft-Flash", "failcraft-x-", "gke_corp_prod", "failcraft-"+strings.Repeat("a", 33)
func TestKubeconfigPathIsUnderHome(t *testing.T) // == filepath.Join(home, "kube", "failcraft-x.kubeconfig"); dir mode 0700
func TestKubeconfigPathRefusesDotKube(t *testing.T) // t.Setenv("HOME", tmp); home tmp/.kube/fc → errors.Is(err, ErrRefused), message contains ".kube"
func TestCheckAcceptsKindConfig(t *testing.T)  // kindConfig("failcraft-x", "https://127.0.0.1:6443") → nil
func TestCheckRefuses(t *testing.T)            // table, each → ErrRefused + reason substring: second context "gke_corp_prod" ("exactly one context");
    // current-context "kind-dev"; cluster "kind" ("failcraft-"); server "https://34.1.2.3:443" ("loopback"); "https://kubernetes.docker.internal:6443" ("loopback");
    // "http://127.0.0.1:6443" ("https"); Exec{Command:"gke-gcloud-auth-plugin"} ("exec"); AuthProvider ("auth-provider"); Token ("token"); Username ("basic"); Impersonate ("impersonat"); no client cert ("client certificate")
// cluster_test.go — fakeAPI(t) = httptest.NewTLSServer answering /version, counting requests; the kubeconfig file points at it
func TestOpenIgnoresAmbientKubeconfig(t *testing.T) // t.Setenv("KUBECONFIG", poison) (context "gke_corp_prod", server https://10.255.255.1); our file → fakeAPI;
    // Open succeeds; c.REST.Host == ts.URL; os.Getenv("KUBECONFIG") == ""; poison bytes unchanged
func TestOpenRefusesTamperedFile(t *testing.T)      // file server rewritten to https://10.0.0.1 → ErrRefused; fakeAPI count 0
func TestOpenRefusesLoopbackImpostor(t *testing.T)  // file valid but live() returns a different server port → ErrRefused "does not match"; count 0
func TestOpenRefusesMissingCluster(t *testing.T)    // live() returns error → ErrRefused; count 0
func TestOpenTightensMode(t *testing.T)             // file 0644 → 0600 after Open
// access_test.go — fake clientset
func TestReadyPods(t *testing.T)    // a Running+Ready, b NotReady, c Ready with DeletionTimestamp, d other label → ["a"]
func TestWaitReady(t *testing.T)    // deployment 1/2, set to 2/2 after 1.5 s → nil within 5 s; 1 s timeout on 1/2 → error contains "deployment/checkout 1/2"
func TestWaitReadyNamed(t *testing.T) // pg 1/1, checkout 0/3, names ["pg"] → nil
func TestProxyURLs(t *testing.T)    // PodProxyURL("checkout-abc", 8080) == "https://127.0.0.1:6443/api/v1/namespaces/failcraft-flashsale/pods/checkout-abc:8080/proxy"; ServiceProxyURL likewise
// static_test.go
func TestNoAmbientKubeAccess(t *testing.T) // walks ../../ (cli/) *.go except this file; fails naming file:line on:
    // `clientcmd.` outside internal/kube/*.go (non-test); `NewDefaultClientConfigLoadingRules|RecommendedHomeFile|BuildConfigFromFlags|NewDefaultPathOptions|InClusterConfig|NewConfigFlags` anywhere;
    // import "helm.sh/helm/v4/pkg/cli"; `"KUBECONFIG"` or `".kube"` outside internal/kube/{guard.go,paths.go}, internal/kube/*_test.go, internal/kube/k8sit/, cli/e2e/;
    // regexp exec\.Command(Context)?\([^)]*"(kubectl|helm|kind|k3d|minikube|gcloud)"
```

- [ ] **Step 2:** Run `cd cli && go get k8s.io/client-go@latest k8s.io/api@latest k8s.io/apimachinery@latest sigs.k8s.io/kind@v0.33 helm.sh/helm/v4@latest sigs.k8s.io/yaml@latest && go test -race ./internal/kube/...`. Expected: FAIL (undefined symbols). If MVS reports skewed `k8s.io/*` versions, align them to Helm v4's and note it under "Rulings needed".
- [ ] **Step 3:** Implement the files above. Then run `go mod tidy`.
- [ ] **Step 4:** Run `cd cli && go test -race ./internal/kube/... && golangci-lint run ./internal/kube/...`, then `make go-test go-lint`. Expected: PASS, no lint issues, and P6a's suites still green.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: kind cluster lifecycle, image loading, and the live-test harness

**Group A2.**

**Files:**
- Create: `cli/internal/kube/kind/{kind.go,config.go,kind_test.go,config_test.go,kind_k8s_test.go}`, `cli/internal/kube/k8sit/k8sit.go`
- Modify: `cli/internal/kube/deps.go` (remove the kind line), `cli/internal/docker/docker.go` (+ `docker_test.go`), `Makefile`, `.gitignore`

**Interfaces:**
- Consumes: `kube.ValidateName`, `kube.KubeconfigPath`, `kube.ErrRefused`, `kube.Open` (Task 1); `docker.Client.Exec` (P6a).
- Produces:

```go
package kind
type Provider interface {                       // realProvider wraps sigs.k8s.io/kind/pkg/cluster.Provider (ProviderWithDocker)
    Create(name string, config []byte, kubeconfigPath string) error // CreateWithRawConfig, CreateWithKubeconfigPath, CreateWithWaitForReady(3m), no usage/salutation
    Delete(name, kubeconfigPath string) error
    List() ([]string, error)
    KubeConfig(name string) ([]byte, error)     // provider.KubeConfig(name, false)
    LoadImage(name string, archive []byte) error // nodeutils.LoadImageArchive on every ListInternalNodes(name)
}
type Profile string                               // "lean" | "full"
const EntryNodePort = 30080
type Spec struct{ Cluster string; Profile Profile; EntryHostPort int }
func Config(s Spec) ([]byte, error)               // kind.x-k8s.io/v1alpha4 YAML (sigs.k8s.io/yaml)
func FreePort() (int, error)                      // listen 127.0.0.1:0, close
type Manager struct{ P Provider; Home string }
func New(home string) *Manager
func (m *Manager) Exists(name string) (bool, error)
func (m *Manager) Ensure(ctx context.Context, s Spec) (created bool, err error)
func (m *Manager) Delete(name string) error
func (m *Manager) Live(name string) ([]byte, error) // kube.LiveKubeconfig: ErrRefused unless ValidateName passes and Exists
func (m *Manager) LoadImage(name string, archive []byte) error
// internal/docker
func (c Client) ImageSave(ctx context.Context, ref string) ([]byte, error) // argv: image save <ref>
// Info gains: CgroupVersion string (docker info JSON "CgroupVersion")

//go:build k8s
package k8sit
type Env struct{ Home, Cluster, Poison string }
func Setup(t *testing.T) Env
```

- `Config`:
  - `networking.apiServerAddress: "127.0.0.1"`.
  - Nodes: `control-plane` (lean), or `control-plane, worker, worker` (full).
  - `extraPortMappings` on the control-plane only: `[{containerPort: 30080, hostPort: s.EntryHostPort, listenAddress: "127.0.0.1", protocol: TCP}]`.
- `Ensure`:
  1. Run `ValidateName`, then compute the path.
  2. If the cluster exists and the kubeconfig file exists, return `false, nil`. If it exists but the file is missing, error `cluster <n> exists but its kubeconfig is gone: run failcraft down --purge`.
  3. Otherwise call `Create(name, Config(s), path)`, `chmod 0600` the file, and return `true`.
- `Delete`:
  1. Run `ValidateName` (ErrRefused, no call).
  2. Return nil when the cluster does not exist.
  3. Otherwise call `Delete(name, path)` and remove the file.
- `Setup` (owner-run only):
  1. `t.Skip("set FAILCRAFT_K8S_IT=1 to run Kubernetes integration tests (owner only)")` unless the variable is `1`.
  2. Set `FAILCRAFT_HOME` to `t.TempDir()`.
  3. Write a poison kubeconfig (context `poison-company`, server `https://10.255.255.1:443`) and set `KUBECONFIG` to it.
  4. Set the cluster to `failcraft-it-` + 6 random hex.
  5. Record `os.Stat` of `$HOME/.kube` and `$HOME/.kube/config` (mtime and size only; the file is never opened).
  6. In `t.Cleanup`: `Manager.Delete`; assert the poison bytes are unchanged; assert both stats are unchanged.
- Makefile (+ `.PHONY`):
  - `go-vet-k8s`: `cd cli && go vet -tags k8s ./... && golangci-lint run --build-tags k8s ./...`.
  - `.gitignore`: no change unless a new path appears.

- [ ] **Step 1: Write the failing tests**

```go
func TestConfigLean(t *testing.T)   // yaml.Unmarshal: apiVersion "kind.x-k8s.io/v1alpha4", kind "Cluster"; 1 node role control-plane;
    // extraPortMappings == [{containerPort 30080, hostPort 41234, listenAddress "127.0.0.1", protocol "TCP"}]; networking.apiServerAddress "127.0.0.1"
func TestConfigFull(t *testing.T)   // roles [control-plane, worker, worker]; mapping only on node 0
func TestEnsureCreatesWithIsolatedKubeconfig(t *testing.T) // fake records Create(name "failcraft-flashsale", config == Config(spec), path == home/kube/failcraft-flashsale.kubeconfig); fake writes the file 0644 → 0600; created true
func TestEnsureReusesExisting(t *testing.T)  // List has the name, file present → no Create; created false
func TestEnsureExistingWithoutKubeconfig(t *testing.T) // → error contains "failcraft down --purge"
func TestEnsureRefusesForeignNames(t *testing.T) // "kind", "dev", "failcraft" → errors.Is(kube.ErrRefused); fake saw no call
func TestDeleteOnlyOwnClusters(t *testing.T) // List ["kind","failcraft-flashsale"]: Delete("kind") refused, no call; Delete("failcraft-flashsale") → Delete(name, ourPath), file removed; Delete("failcraft-gone") → nil, no call
func TestLiveRefusesUnknown(t *testing.T)    // Live("failcraft-gone") → ErrRefused; Live("dev") → ErrRefused
func TestFreePortIsLoopback(t *testing.T)    // 1024 < p < 65536; net.Listen("tcp","127.0.0.1:p") succeeds
func TestImageSave(t *testing.T)             // fake exec args == ["image","save","failcraft-services:dev"]
func TestInfoCgroupVersion(t *testing.T)     // docker info JSON {"CgroupVersion":"2"} → Info.CgroupVersion "2"
// kind_k8s_test.go (//go:build k8s; owner only)
func TestKindLifecycle(t *testing.T) // env := k8sit.Setup(t); Ensure lean → file 0600 at KubeconfigPath; kube.Open(…, m.Live) ok; 1 node; Delete → file gone, List lacks the name
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/kind/... ./internal/docker/...`. Expected: FAIL.
- [ ] **Step 3:** Implement. `realProvider` is the only code that calls the kind library.
- [ ] **Step 4:** Run `cd cli && go test -race ./internal/kube/kind/... ./internal/docker/... && golangci-lint run ./internal/kube/kind/... ./internal/docker/... && make go-vet-k8s`. Expected: PASS; vet clean. Do **not** run the k8s-tagged test.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Helm runner and the pinned add-on catalogue

**Group A2.** `pin-charts` uses public HTTPS and OCI only (no cluster, no Helm CLI).

**Files:**
- Create: `cli/internal/kube/helm/{helm.go,helm_test.go}`, `cli/internal/addons/{addons.json,addons.go,fetch.go,addons_test.go,fetch_test.go}`, `cli/cmd/pin-charts/main.go`
- Modify: `cli/internal/kube/deps.go` (remove the Helm line)

**Interfaces:**
- Consumes: `kube.Cluster.RESTClientGetter()` (Task 1); go-containerregistry (present).
- Produces:

```go
package helm
type Runner struct{ /* getter + per-namespace *action.Configuration (secret driver) */ }
func New(c *kube.Cluster) *Runner                 // action.Configuration.Init(c.RESTClientGetter(), ns, "secret"); no cli.New, no HELM_* env, no registry client
type Release struct{ Name, Namespace string; Chart *chart.Chart; Values map[string]any; Wait bool; Timeout time.Duration; CreateNamespace bool }
func (r *Runner) Apply(ctx context.Context, rel Release) error          // history exists → Upgrade, else Install
func (r *Runner) Uninstall(ctx context.Context, name, namespace string) error // not found → nil
func (r *Runner) Installed(name, namespace string) (chartVersion string, ok bool, err error)

package addons
type Addon struct {
    Name      string         `json:"-"`
    Repo      string         `json:"repo"`      // https Helm repo URL or oci://registry/path
    Chart     string         `json:"chart"`
    Version   string         `json:"version"`
    Source    string         `json:"source"`    // pin-charts: https://…/<chart>-<version>.tgz | oci://<repo>/<chart>@sha256:<manifest>
    SHA256    string         `json:"sha256"`    // pin-charts: sha256 of the chart .tgz
    Release   string         `json:"release"`
    Namespace string         `json:"namespace"`
    Values    map[string]any `json:"values"`
    Requires  []string       `json:"requires"`
    MemMiB    int            `json:"mem_mib"`   // estimate (research); replaced by owner measurement later
    License   string         `json:"license"`
    Images    []string       `json:"images"`    // pin-charts: images the chart renders with Values
}
type Catalogue map[string]Addon
var DefaultAddons = []string{"envoy-gateway", "metrics-server"}
func Load() (Catalogue, error)
func (c Catalogue) Order(names []string) ([]Addon, error) // transitive Requires; dependencies first; ties by name
func Fetch(ctx context.Context, cacheDir string, a Addon, hc *http.Client) (*chart.Chart, error)
func (c Catalogue) Install(ctx context.Context, r *helm.Runner, names []string, cacheDir string, progress io.Writer) error
```

- Catalogue rows (values verbatim; versions are the latest stable unless pinned below):

  | Name | Namespace | Values | Requires | `mem_mib` |
  | --- | --- | --- | --- | --- |
  | `metrics-server` | `kube-system` | `{"args":["--kubelet-insecure-tls"]}` | — | 64 |
  | `envoy-gateway` (oci `docker.io/envoyproxy/gateway-helm`, 1.10.x) | `envoy-gateway-system` | `{}` | — | 256 |
  | `keda` (2.21.x) | `keda` | `{}` | — | 300 |
  | `argo-rollouts` (app v1.10) | `argo-rollouts` | `{"dashboard":{"enabled":false}}` | — | 150 |
  | `chaos-mesh` (2.8.x) | `chaos-mesh` | `{"chaosDaemon":{"runtime":"containerd","socketPath":"/run/containerd/containerd.sock"},"dashboard":{"create":false}}` | — | 300 |
  | `istio-base` | `istio-system` | `{}` | — | 0 |
  | `istiod` | `istio-system` | `{"profile":"ambient"}` | `istio-base` | 500 |
  | `istio-cni` | `istio-system` | `{"profile":"ambient"}` | `istiod` | 100 |
  | `ztunnel` | `istio-system` | `{}` | `istio-cni` | 200 |
  | `cloudnative-pg` | `cnpg-system` | `{}` | — | 150 |
  | `strimzi` | `strimzi` | `{"watchAnyNamespace":true}` | — | 300 |

  Every row has licence `Apache-2.0`, and `release` equal to its name.
- `Fetch`:
  - The cache is `<cacheDir>/<sha256>.tgz` (0600). The digest is verified on every read, including cache hits; a mismatch removes the file and errors `chart <name>: sha256 mismatch`.
  - `https` sources only, with a 50 MiB cap (error "larger than").
  - `oci` sources: `remote.Image` by digest, then the layer with media type `application/vnd.cncf.helm.chart.content.v1.tar+gzip`.
  - Load with the v4 archive loader.
- `Install`: run `Order`, then for each add-on skip it when `Installed` reports the same version; otherwise `Fetch` and `Apply{Wait: true, Timeout: 5m, CreateNamespace: true}`. Print one line per add-on to `progress`.
- `pin-charts [-only name]`:
  1. For https repos: read `index.yaml`, take the chart version's first URL (resolved against the repo), download it and hash it. For oci repos: resolve `<repo>/<chart>:<version>` to its manifest digest and hash the chart layer.
  2. Render the chart client-only (`action.NewInstall`, `DryRun`, `ClientOnly`, with Values) and collect the image refs with ``(?m)^\s*-?\s*image:\s*"?([^"\s]+)`` (sorted, unique).
  3. Write `addons.json` with sorted keys, 2-space indentation and a final newline.
- The cache dir is `<FAILCRAFT_HOME>/charts`; Task 8 passes it.

- [ ] **Step 1: Write the failing tests**

```go
// addons_test.go
func TestCatalogueIsPinned(t *testing.T)   // every entry: SHA256 ^[0-9a-f]{64}$; Source "https://…\.tgz" or "oci://…@sha256:[0-9a-f]{64}"; Version != ""; Namespace != "" && != "default"
func TestCatalogueLicencesAreOSI(t *testing.T)   // License ∈ {Apache-2.0, MIT, BSD-3-Clause}
func TestCatalogueHasNoForbiddenImages(t *testing.T) // no Images entry contains "bitnami/"; every entry except istio-base has ≥ 1 image
func TestOrderAddsRequirements(t *testing.T) // Order(["ztunnel"]) names == [istio-base istiod istio-cni ztunnel]; Order(["metrics-server","keda"]) == [keda metrics-server]; Order(["nope"]) error contains "nope"
// fetch_test.go — chart tgz built in the test (Chart.yaml name "x", version 0.1.0)
func TestFetchVerifiesDigest(t *testing.T)  // TLS httptest: right SHA → chart Name "x", cache file 0600; server closed → second Fetch from cache; wrong SHA → "sha256 mismatch", no cache file
func TestFetchRefusesPlainHTTP(t *testing.T) // Source "http://…" → error contains "https"
func TestFetchSizeLimit(t *testing.T)       // server streams 51 MiB → error contains "larger than"
func TestFetchOCI(t *testing.T)             // pkg/registry in httptest: push a chart-layer artifact; Source "oci://<host>/charts/x@sha256:…" → chart "x"
// helm_test.go — Runner over action.Configuration{Releases: storage.Init(driver.NewMemory()), KubeClient: &kubefake.PrintingKubeClient{Out: io.Discard}}
func TestApplyInstallsThenUpgrades(t *testing.T) // Apply twice → revision 2, status deployed; Installed → ("0.1.0", true)
func TestUninstallMissingIsNil(t *testing.T)
func TestInstallSkipsCurrentVersion(t *testing.T) // addons.Install twice with the memory runner → revision stays 1
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/addons/... ./internal/kube/helm/...`. Expected: FAIL.
- [ ] **Step 3:** Implement. Then run `cd cli && go run ./cmd/pin-charts` once (network; public HTTPS and OCI only) to fill in `source`, `sha256` and `images`. Check the values keys against each chart's `values.yaml` with ctx7.
- [ ] **Step 4:** Run `cd cli && go test -race ./internal/addons/... ./internal/kube/helm/... && golangci-lint run ./internal/addons/... ./internal/kube/helm/... ./cmd/pin-charts/...`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Kubernetes rendering of presets 1–4

**Group A2.**

**Files:**
- Create: `cli/internal/kube/render/{render.go,chart.go,render_test.go}`, `cli/internal/kube/render/testdata/preset1.golden.yaml`
- Modify: `cli/internal/stack/service.go`, `cli/internal/stack/compose.go` (+ `compose_test.go`), `cli/internal/flashsale/render.go`, `cli/internal/flashsale/nginx.go` (+ `render_test.go`)

**Interfaces:**
- Consumes: `flashsale.Services`, `stack.Service`, `images.Table`, `stack.Secrets` (P6a).
- Produces:

```go
// stack.Service gains (Kubernetes only; RenderCompose errors on Replicas > 1 and ignores the rest):
Replicas int   // 0 or 1 = one pod
Entry    bool  // its first port is NodePort 30080
Stateful bool  // StatefulSet; Volumes become 1 GiB volumeClaimTemplates (default StorageClass)
Headless bool  // also Service "<name>-pods", clusterIP None
PodName  bool  // env FAILCRAFT_POD_NAME from fieldRef metadata.name
// flashsale.RenderOptions gains: Target string ("" | "docker" | "k8s"), Namespace string (k8s)
package render
type Manifest struct{ APIVersion, Kind, Name string; Obj any } // Obj: k8s.io/api typed object, or map[string]any for CRDs
func Render(ns, sim string, svcs []stack.Service) ([]Manifest, error)
func YAML(ms []Manifest) ([]byte, error)                           // sorted by kind order (Secret, ConfigMap, Service, StatefulSet, Deployment, then CRDs added later by name) then name; "---\n" joined
func Chart(release, version string, ms []Manifest) (*chart.Chart, error) // apiVersion v2; one template "templates/<kind>-<name>.yaml" each; every "{{" → `{{ "{{" }}`
```

- Mapping from each `stack.Service` (exact):
  - **Secret** `<name>-env`, with `stringData = Env`, when Env is non-empty. The container gets `envFrom: [{secretRef: <name>-env}]`.
  - **ConfigMap** `<name>-files`, with key `f<i>` per File, mounted read-only with `subPath` at `Target`.
  - **Deployment**, or a **StatefulSet** (`serviceName: <name>`) when `Stateful`:
    - labels `app.kubernetes.io/name: <name>`, `app.kubernetes.io/part-of: failcraft`, `dev.failcraft.sim`, `dev.failcraft.box`, `dev.failcraft.kind`; the selector is the name label;
    - `replicas: max(1, Replicas)`;
    - one container `main`; `args: Command` (Compose `command` overrides CMD, so it maps to Kubernetes `args`);
    - `imagePullPolicy: Never` when `DevImage`, else `IfNotPresent`;
    - `containerPort` for each port;
    - `readinessProbe` from `Health`: `CMD` → `exec: Test[1:]`; `CMD-SHELL` → `exec: ["sh","-c",Test[1]]`; `periodSeconds: IntervalS`, `timeoutSeconds: TimeoutS`, `failureThreshold: 3`;
    - `resources.limits.cpu` = CPUs × 1000 m when CPUs > 0, and `resources.requests.memory` = `<MemEstimateMiB>Mi`.
  - **Hardened:**
    - container: `allowPrivilegeEscalation: false`, `capabilities.drop: [ALL]`, `seccompProfile: RuntimeDefault`;
    - pod: `runAsNonRoot: true`, `terminationGracePeriodSeconds: 2`.
  - **Service** `<name>`: ClusterIP with ports named `p<port>`. `Entry` makes it NodePort, with `nodePort: 30080` on the first port.
- `flashsale.Services` with `Target "k8s"`:
  - **checkout:** one service named after the box, with `Replicas: n`, `PodName`, `Headless`, and `"replica": 0` in the config.
  - **load_balancer:** `Entry`; its nginx config comes from `nginxConfResolve(algorithm, "<checkout>-pods.<ns>.svc.cluster.local")`. That function adds `resolver kube-dns.kube-system.svc.cluster.local valid=1s ipv6=off;` and `zone checkout 64k;`, and renders one `server <host>:8080 resolve;`. Every other directive is P6a's (`proxy_next_upstream off;`, `proxy_ignore_client_abort on;`).
  - **postgres:** `Stateful`.
  - **toxiproxy:** `Ports = [8474, <every proxy listen port>]`.
  - `DependsOn` is left empty.
  - The Docker output is byte-identical to before.
- Kubernetes names: every service name must match `^[a-z]([a-z0-9-]*[a-z0-9])?$` (≤ 63). Otherwise error `box <id>: "<name>" is not a valid Kubernetes name`.

- [ ] **Step 1: Write the failing tests**

```go
// render_test.go — preset 01 via flashsale.Services(d, {Target:"k8s", Namespace:"failcraft-flashsale", Secrets: fixed hex, Images: test table})
func TestPreset1Golden(t *testing.T)                // YAML == testdata/preset1.golden.yaml (UPDATE_GOLDEN=1 rewrites)
func TestRenderIsDeterministic(t *testing.T)        // 20 renders byte-equal
func TestCheckoutIsOneDeploymentWithPodName(t *testing.T) // one Deployment "checkout", replicas 3, env FAILCRAFT_POD_NAME fieldRef metadata.name; Service "checkout-pods" clusterIP "None"; no object named "checkout-1"
func TestEntryIsNodePort(t *testing.T)              // Service "lb" type NodePort, ports[0] {port 8080, nodePort 30080}; it is the only NodePort
func TestSecretsAreNotInlined(t *testing.T)         // no container env value contains Secrets.PGApp or PGSuper; Secret "checkout-env" stringData FAILCRAFT_DSN contains PGApp
func TestHardenedSecurityContext(t *testing.T)      // checkout: runAsNonRoot, no privilege escalation, drop [ALL], RuntimeDefault, imagePullPolicy Never; pg: no securityContext
func TestPostgresIsStatefulSet(t *testing.T)        // StatefulSet "pg": volumeClaimTemplates[0] "pg-data" 1Gi mounted at /var/lib/postgresql; args[0] "postgres"
func TestToxiproxyServiceCarriesProxyPorts(t *testing.T) // Service "fc-toxiproxy" ports {8474, 15432, 18080}
func TestNginxResolvesPods(t *testing.T)            // ConfigMap "lb-files" contains "server checkout-pods.failcraft-flashsale.svc.cluster.local:8080 resolve;", "proxy_next_upstream off;"; p2c → "random two least_conn;"
func TestInvalidKubeNamesRefused(t *testing.T)      // box id "pg-" → error contains "not a valid Kubernetes name"
func TestChartEscapesTemplates(t *testing.T)        // File "{{ x }}" → template contains `{{ "{{" }} x }}`; Helm engine.Render(chart) returns "{{ x }}"
// stack/compose_test.go
func TestComposeRefusesReplicas(t *testing.T)       // Service{Replicas: 2} → error contains "replicas"
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/render/... ./internal/stack/... ./internal/flashsale/...`. Expected: FAIL.
- [ ] **Step 3:** Implement. Generate the golden once with `UPDATE_GOLDEN=1`, read it, and check every object against the mapping above.
- [ ] **Step 4:** Run the same packages plus `golangci-lint run` on them. Expected: PASS. P6a's `compose-preset1.golden.json` test passes **unchanged**.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Checkout seeds its RNG from the pod name

**Group S** (services module; any time no P6b or P6c task edits `services/internal/checkout`).

**Files:**
- Modify: `services/internal/checkout/config.go`, `services/internal/checkout/server.go`, `services/cmd/checkout/main.go`, `services/internal/checkout/config_test.go`

**Interfaces:**
- Produces:
  - `Config` gains `PodName string` with tag `json:"-"`; `main` sets it from `FAILCRAFT_POD_NAME`.
  - `func ReplicaSeed(c Config) (uint64, error)`:
    - `Replica > 0` → `uint64(Replica)`;
    - `Replica == 0` and `PodName != ""` → FNV-1a-64 of `PodName`;
    - otherwise error `replica 0 needs FAILCRAFT_POD_NAME`.
  - `NewServer` uses `rand.NewPCG(0, seed)`. The Docker behaviour (`replica ≥ 1`) is unchanged.

- [ ] **Step 1: Write the failing test**

```go
func TestReplicaSeed(t *testing.T) // {Replica: 2} → 2; {PodName: "checkout-7d9-abc"} → fnv64a("checkout-7d9-abc"); "…abc" vs "…abd" differ; {} → error contains "FAILCRAFT_POD_NAME"
```

- [ ] **Step 2:** Run `cd services && go test -race ./internal/checkout/ -run TestReplicaSeed`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race ./... && golangci-lint run ./...`. Expected: PASS (integration-tagged tests are not run here).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Kubernetes preflight

**Group A2.**

**Files:**
- Create: `cli/internal/preflight/kube.go`, `cli/internal/preflight/kube_test.go`
- Modify: `cli/internal/preflight/preflight.go` (`Facts.NoCompose bool` skips the Compose check)

**Interfaces:**
- Consumes: `preflight.Facts`, `Evaluate`, `HeadroomMiB`, `Report` (P6a); `kube.Cluster` (Task 1). It does not import `internal/addons` or read `docker.Info.CgroupVersion` (Tasks 2–3 run in parallel). Task 8 passes the cgroup version and the add-on memory figures in.
- Produces:

```go
const (LeanNodesMiB = 700; FullNodesMiB = 1500) // estimates (research: 3-node kind ~1–1.5 GB)
type KubeFacts struct{ Docker Facts; CgroupVersion, Profile string; Mesh bool }
func EvaluateKube(f KubeFacts, svcs []stack.Service, imgs images.Table, addonMiB map[string]int) Report // add-on name → MemMiB
type ClusterFacts struct{ MetricsAPI bool; DefaultStorageClass string; AllocatableMiB int64; GatewayClass bool }
func GatherCluster(ctx context.Context, c *kube.Cluster) ClusterFacts
func EvaluateCluster(f ClusterFacts, needMiB int, needMetrics, needGateway bool) Report
```

- `EvaluateKube`:
  - It calls `Evaluate(f.Docker with NoCompose, svcs + pseudo-services, imgs)`. The pseudo-services are `{"kind nodes (<profile>)", nodesMiB}` and one `{"add-on <name>", MiB}` per `addonMiB` entry (sorted by name), so the existing memory rule and its numbers apply.
  - It adds:
    - **refuse** `the service mesh needs --profile full (≈10–14 GB)` when `Mesh` and the profile is lean;
    - **warn** `cgroup v<n>: kind add-ons expect cgroup v2` when `CgroupVersion != "2"`.
- `GatherCluster` reads discovery for `metrics.k8s.io/v1beta1`, the StorageClass annotated `storageclass.kubernetes.io/is-default-class: "true"`, the sum of node `allocatable.memory` in MiB, and whether any GatewayClass exists (dynamic client).
- `EvaluateCluster` refuses when:
  - there is no default StorageClass (hint: `kind's "standard" class is missing: failcraft down --purge`);
  - `needMetrics` and there is no metrics API;
  - `needGateway` and there is no GatewayClass;
  - `AllocatableMiB < needMiB`.

- [ ] **Step 1: Write the failing tests**

```go
func TestKubeRefusesMeshOnLean(t *testing.T)     // Mesh, lean → Refused, detail contains "--profile full"; full → not refused for that reason
func TestKubeCountsAddonsAndNodes(t *testing.T)  // svcs 500 + metrics-server 64 + envoy-gateway 256 + lean 700: Report.MemMiB == 1520; MemTotal set so need == free + 1 MiB → Refused; 30% more memory → not refused
func TestKubeSkipsCompose(t *testing.T)          // ComposeErr set → no Compose item, not refused
func TestKubeWarnsCgroupV1(t *testing.T)         // CgroupVersion "1" → Warn item, not refused
func TestClusterChecks(t *testing.T)             // no default SC → Refused, hint "standard"; needMetrics without metrics → Refused; allocatable 1000 < 2000 → Refused; all present → not refused
func TestGatherCluster(t *testing.T)             // fake clientset: SC "standard" default; nodes 2Gi + 2Gi → 4096; fake discovery lists metrics.k8s.io/v1beta1 → MetricsAPI true
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/preflight/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd cli && go test -race ./internal/preflight/... && golangci-lint run ./internal/preflight/...`. Expected: PASS, with P6a's preflight tests unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: `environment.kubernetes` in run files

**Group A2.** Only when no Rust-lane task is editing `schema/` or running `make schema`.

**Files:**
- Modify: `schema/src/run_file.rs`, `schema/src/lib.rs` (re-export), `packages/schema-ts/src/index.ts` (exports `KubeEnvironment`), `cli/internal/engine/types.go` (+ `engine_test.go`); generated through `make schema`: `schema/generated/run-file.schema.json`, `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Produces:

```rust
pub struct Environment { /* …P6a fields… */
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubeEnvironment>,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct KubeEnvironment { pub kind_version: String, pub node_image: String, pub server_version: String,
    pub nodes: u32, pub profile: String, pub addons: BTreeMap<String, String> } // add-on name → chart version
```

- In Go: `Environment.Kubernetes *KubeEnvironment` with tag `json:"kubernetes,omitempty"`, and a `KubeEnvironment` struct with identical JSON names.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn environment_kubernetes_is_optional() { /* P6a-shaped JSON without the key deserializes; None serializes with no "kubernetes"; Some round-trips equal */ }
```
```go
func TestEnvironmentKubernetesOmitted(t *testing.T) // json.Marshal(Environment{}) has no "kubernetes"; with Kubernetes set, keys kind_version…addons present
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-schema environment_kubernetes && cd cli && go test ./internal/engine/ -run TestEnvironmentKubernetesOmitted`. Expected: FAIL.
- [ ] **Step 3:** Implement, then run `PATH=/opt/homebrew/bin:$PATH make schema` and `cargo fmt -p failcraft-schema`.
- [ ] **Step 4:** Run `cargo test --locked --workspace` (it includes `golden_cases_match`), `PATH=/opt/homebrew/bin:$PATH make schema-check` and `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck`. Expected: PASS, every golden unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: `up`, `down` and `doctor` on the Kubernetes target

**Group A3 — after A2.**

**Files:**
- Create: `cli/cmd/failcraft/kube.go`, `cli/cmd/failcraft/kube_test.go`
- Modify: `cli/cmd/failcraft/{up.go,down.go,doctor.go,app.go,lifecycle_test.go}` (the old "arrives with P8" test becomes `TestUpK8sNeedsConfirmation`), `cli/internal/stack/state.go` (+ `state_test.go`), `cli/internal/flashsale/design.go` (`AddonsFor`)

**Interfaces:**
- Consumes: Tasks 1–4 and 6; `a.migrate` and `a.confirm` (P6a).
- Produces:

```go
// stack
type KubeState struct{ Cluster, Namespace, Profile string; EntryPort int; Addons []string }
// State gains: Target string (""/"docker" | "k8s"), Kube *KubeState
func WriteManifests(home, sim string, b []byte) error   // stacks/<sim>/manifests.yaml, 0600; RemoveState also removes it
// flashsale
func AddonsFor(d Design) []string                       // Task 8: addons.DefaultAddons; Tasks 11–19 extend it
// cmd (app seams; nil = real)
type kubeSeams struct {
    kind    kind.Provider
    open    func(ctx context.Context, home, cluster, ns string, live kube.LiveKubeconfig) (*kube.Cluster, error)
    helm    func(c *kube.Cluster) *helm.Runner
    forward func(ctx context.Context, c *kube.Cluster, pod string, port int) (string, func(), error)
}
// app gains: kube kubeSeams
func (a *app) upKube(ctx context.Context, sim string, f upFlags) error
func (a *app) downKube(ctx context.Context, sim string, purge bool) error
```

- `up --target k8s [--profile lean|full]`, in exact order:
  1. `kube.Isolate()`. Then `kube.ValidateName(project)`, so a `FAILCRAFT_PROJECT` override must keep the prefix; otherwise exit 2.
  2. `realDesign` and `validateDesign` (P6a). Then `flashsale.Services(d, {Target: "k8s", Namespace: project, …})`.
  3. `addons.Load().Order(flashsale.AddonsFor(d))`, then `EvaluateKube(KubeFacts{Docker: Gather(…), CgroupVersion: info.CgroupVersion, Profile, Mesh}, svcs, imgs, {name: MemMiB})`. Refused → exit 2, nothing created.
  4. `confirm("Create kind cluster <project> (<profile>, <n> node(s)) and start <k> workloads with add-ons <list>? [y/N]")`.
  5. `EntryPort` = the previous state's port when the cluster exists, else `kind.FreePort()`.
  6. `Manager.Ensure`.
  7. `open(…, m.Live)`. ErrRefused → exit 2.
  8. `SaveState` with `Target: "k8s"` and `Kube`. This happens before any install, so `down` always finds it.
  9. If any service has `DevImage`: `docker.ImageSave`, then `Manager.LoadImage`.
  10. `Install` add-ons into the cache `<home>/charts`.
  11. `GatherCluster` and `EvaluateCluster(needMiB = Σ svc MemEstimateMiB, needMetrics = false, needGateway = false)`. Refused → exit 2. Tasks 13 and 14 set the two flags.
  12. `render.Render` → `YAML` → `WriteManifests` → `Chart(project, version)` → `Apply{Name: project, Namespace: project, CreateNamespace: true, Wait: false}`.
  13. `WaitReady(5m, <postgres box>)`, then `ReadyPods("app.kubernetes.io/name=<pg>")[0]`, then `forward(pod, 5432)`, then `a.migrate(ctx, flashsale.SuperDSN(hostport, PGSuper), PGApp)`. On `IsAuthError` the hint is `failcraft down --purge`. Stop the forward afterwards.
  14. `WaitReady(5m)` for every workload.
  15. Print:
      - `<sim> design <id> is up (cluster <project>, profile <p>)`;
      - `  entry  http://127.0.0.1:<EntryPort>`;
      - `  kubeconfig  <path>  (only this file; failcraft never uses ~/.kube)`.

      Then serve the UI unless `--no-ui`.
- `down` (Kubernetes when the state's `Target` is `k8s`, or there is no state and `Manager.Exists(project)`):
  - without `--purge`: `open`, then `Uninstall(project, project)`. The cluster and PVCs are kept. Print `… is down (cluster <project> kept; --purge deletes it)`.
  - with `--purge`: `confirm`, then `Manager.Delete(project)`, then `RemoveState`.
  - A failed `open` during a purge does not block the delete.
- `doctor --target k8s` prints `EvaluateKube` for preset 1 with the default add-ons. When the cluster exists and opens, it also prints `EvaluateCluster`.

- [ ] **Step 1: Write the failing tests** (`kube_test.go`; fake kind provider, an `open` that returns a fake-clientset `*kube.Cluster`, a memory Helm runner, a fake forward returning `127.0.0.1:15999`, and the recorded `migrate`)

```go
func TestUpK8sOrder(t *testing.T)            // event log == [kind.Create, open, state(Target k8s), docker image save failcraft-services:dev, kind.LoadImage, addon envoy-gateway, addon metrics-server,
    // release failcraft-flashsale/failcraft-flashsale, forward pg-0:5432, migrate host 127.0.0.1:15999 user failcraft]; exit 0; out contains "entry  http://127.0.0.1:" and "kubeconfig"
func TestUpK8sRefusesBadProjectName(t *testing.T) // FAILCRAFT_PROJECT=dev → exit 2; fake kind saw no call
func TestUpK8sNeedsConfirmation(t *testing.T)     // non-interactive without --yes → exit 2; no kind call
func TestUpK8sPreflightRefusal(t *testing.T)      // docker MemTotal 1 GiB → exit 2; no kind call
func TestUpK8sGuardRefusal(t *testing.T)          // open returns fmt.Errorf("x: %w", kube.ErrRefused) → exit 2; Helm never called
func TestUpK8sReusesEntryPort(t *testing.T)       // state EntryPort 41000, cluster listed, kubeconfig present → no Create; out contains "127.0.0.1:41000"
func TestManifestsWritten(t *testing.T)           // stacks/flashsale/manifests.yaml mode 0600, contains "kind: Deployment"
func TestDownK8sKeepsCluster(t *testing.T)        // release uninstalled; kind Delete not called; state kept
func TestDownK8sPurgeDeletesOwnCluster(t *testing.T) // Delete("failcraft-flashsale", home/kube/failcraft-flashsale.kubeconfig); state, compose and manifests files gone
func TestDownK8sWithoutState(t *testing.T)        // no state, List has failcraft-flashsale → --purge --yes deletes it
func TestDoctorK8s(t *testing.T)                  // out contains "kind nodes (lean)" and "add-on metrics-server"
```

- [ ] **Step 2:** Run `cd cli && go test -race ./cmd/failcraft/ ./internal/stack/`. Expected: FAIL.
- [ ] **Step 3:** Implement. The Docker path is untouched apart from dispatching on `--target`.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS (module-wide join).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: `run` and `ui` on the Kubernetes target

**Group A3 — after Task 8.**

**Files:**
- Modify: `cli/cmd/failcraft/{run.go,ui.go,kube.go,kube_test.go}`, `cli/internal/run/{run.go,collector.go,collector_test.go}`

**Interfaces:**
- Consumes: Task 8 state and seams; `kube.Cluster` access methods (Task 1); `Environment.Kubernetes` (Task 7).
- Produces:

```go
// run
type Endpoints struct { LB string; Checkouts []string; Fakepay string
    ListCheckouts func(ctx context.Context) ([]string, error) } // non-nil on k8s: called each tick; Checkouts is the list at reset time
// CollectorConfig gains: ListCheckouts func(ctx context.Context) ([]string, error); replica gauges keyed by URL
// cmd
func (a *app) deps(ctx context.Context, sim string) (realrun.Deps, stack.State, func(), error) // dispatch: Target k8s → kubeStackDeps, else P6a stackDeps
func (a *app) kubeStackDeps(ctx context.Context, st stack.State) (realrun.Deps, func(), error)
```

- `kubeStackDeps`:
  - `LB` = `http://127.0.0.1:<EntryPort>`.
  - `ListCheckouts` = `ReadyPods("app.kubernetes.io/name=<checkout>")` mapped to `PodProxyURL(p, 8080)`.
  - `Fakepay` = `ServiceProxyURL(<pay>, 8080)`.
  - `HTTP` = a copy of `c.HTTP` with a 10 s timeout.
  - `DB` comes from a forward to the Postgres pod.
  - `Reconnect` stops the old forward, finds the ready pod again, forwards again and connects, retrying every 500 ms for up to 60 s.
  - `Faults` = `Executor{Toxi: {Base: ServiceProxyURL("fc-toxiproxy", 8474), HTTP: c.HTTP}, Project: st.Project, Targets: TargetsFor(d)}`.
  - `Env`: `Target "k8s"`, Docker fields from `docker info`, `ComposeVersion ""`, and `Kubernetes` filled with:
    - `kind_version`: the kind library's version;
    - `node_image`: the kind library's default node image;
    - `server_version`: from discovery;
    - `nodes`: the node count;
    - `profile` and `addons`: from `Installed`.
- `ui`'s `stackView`, on Kubernetes: one `ServiceView` per rendered service.
  - `State`: `running` when its workload exists, else `missing`.
  - `Health`: `healthy` when ready == desired, else `starting`.

- [ ] **Step 1: Write the failing tests**

```go
// collector_test.go — httptest servers a and b; each drain returns requests_total{box="checkout",outcome="ok"} 1 and gauge queue_depth{box="checkout"} 2
func TestCollectorFollowsReplicaChanges(t *testing.T) // ListCheckouts: [a] ticks 1–2, [a b] ticks 3–4, [b] tick 5 → per-bucket checkout ok counts 1,1,2,2,1; queue_depth 2,2,4,4,2; no error after a disappears
func TestCollectorListErrorKeepsLastSet(t *testing.T) // ListCheckouts errors on tick 3 → tick 3 uses tick 2's set; the run continues
// kube_test.go — fake clientset: ready pods checkout-x, checkout-y; services pay, fc-toxiproxy; pod pg-0; state EntryPort 41000
func TestKubeStackDepsEndpoints(t *testing.T) // LB "http://127.0.0.1:41000"; ListCheckouts → [PodProxyURL(checkout-x), PodProxyURL(checkout-y)]; Fakepay == ServiceProxyURL("pay",8080);
    // Faults.Toxi.Base == ServiceProxyURL("fc-toxiproxy",8474); Env.Target "k8s"; Env.Kubernetes.Profile "lean"; forward called with ("pg-0", 5432)
func TestRunDispatchesOnTarget(t *testing.T)   // state Target k8s → docker ComposePs never called
func TestStackViewK8s(t *testing.T)            // deployment checkout 2/3 → {checkout, running, starting}; no pg StatefulSet → {pg, missing}
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/run/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement. Gone replicas lose their un-drained counters; mark that line with `// ponytail: metrics of a deleted pod since its last drain are lost; add a preStop drain push if it matters`.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS; P6a's collector and run tests unchanged.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Live suite for presets 1–4, the nightly kind job, and docs

**Group A3 — after Task 9.** The implementer writes and compile-checks the suite; only the owner runs it.

**Files:**
- Create: `cli/e2e/k8s_test.go` (`//go:build k8s`), `.github/workflows/k8s.yml`
- Modify: `Makefile`, `CONTRIBUTING.md`, `README.md`

**Interfaces:**
- Consumes: `k8sit.Setup` (Task 2); P6a's e2e helpers pattern (`TestMain` builds the binary).
- Produces:
  - Makefile targets (+ `.PHONY`):
    - `k8s-it`: `cli-wasm cli-sims services-image`, then `cd cli && FAILCRAFT_K8S_IT=1 go test -tags k8s -count=1 -timeout 60m ./...`. **Owner only.**
  - Helpers in `k8s_test.go`, all run with `k8sit.Setup`'s environment and `FAILCRAFT_PROJECT=<env.Cluster>`:
    - `upK8s(t, design)` runs `up flashsale --target k8s --design <file> --yes --no-ui`;
    - `runK8s(t, scenario, seed)` runs `run --scenario … --seed … --json`;
    - `t.Cleanup` runs `down --purge --yes`.
  - `.github/workflows/k8s.yml`:
    - `on: { schedule: [{cron: "0 3 * * *"}], workflow_dispatch: {} }`, `permissions: contents: read`, `ubuntu-latest`, a 90-minute timeout;
    - steps: checkout (no persisted credentials), `actions/setup-go` (from `go.work`), the Rust toolchain 1.99.1 with target `wasm32-wasip1`, then `make k8s-it`.
  - Docs:
    - `CONTRIBUTING.md` section "Kubernetes target": the safety model (cluster name rule, the kubeconfig path, guard rules, no BYO, `~/.kube` never used), `make go-vet-k8s` for contributors, `make k8s-it` for live runs, and how to inspect with `KUBECONFIG=<FAILCRAFT_HOME>/kube/failcraft-flashsale.kubeconfig`.
    - `README.md`: one line naming `--target k8s`.

- [ ] **Step 1: Write the suite** (the tests are the deliverable; spec §8.9 key effects, on Kubernetes)

```go
func TestK8sPreset1Oversells(t *testing.T)           // preset 01, default scenario, seed 2a → check oversold fail, value > 0; witness has 4 events, the first two reads of equal value
func TestK8sPreset4NeverOversells(t *testing.T)      // preset 04 → oversold pass
func TestK8sSecondRunStartsClean(t *testing.T)       // two runs, same seed, preset 04 → each run's confirmed orders ≤ stock; run 2 ledger contains no order id from run 1
func TestK8sDownKeepsDataPurgeDeletesCluster(t *testing.T) // down → cluster still listed; up again → migrate ok; down --purge → cluster gone, kubeconfig file gone, state gone
func TestK8sNeverTouchesAmbientConfig(t *testing.T)  // after the above: poison KUBECONFIG byte-equal; ~/.kube stat unchanged (Setup's cleanup asserts it too)
```

- [ ] **Step 2:** Run `make go-vet-k8s`. Expected: clean. Do **not** run `make k8s-it`.
- [ ] **Step 3:** Run `make go-test go-lint` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check CONTRIBUTING.md README.md` (if Biome covers Markdown in this repo; otherwise skip it). Expected: PASS.
- [ ] **Step 4: Owner verification.** Not run by agents. The owner runs `make k8s-it` once, and the report states "owner live run pending".
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Kubernetes knobs from the design, target-aware support, gateway topology

**Group B — after P2d is complete.** This task's Step 0 reconciles KD1.

**Files:**
- Create: `cli/internal/flashsale/kube.go`, `cli/internal/flashsale/kube_test.go`, `cli/internal/flashsale/testdata/k8s/{group.json,hpa.json,probes.json,gateway.json,mesh.json,chaos.json,canary.json}`
- Modify: `cli/internal/flashsale/design.go` (`Unsupported(target string)`, topology), `cli/internal/stack/service.go` (types only), `cli/cmd/failcraft/{up.go,run.go}` (pass the target)

**Interfaces:**
- Consumes: P2d's landed design schema (KD1).
- Produces:

```go
// stack (types; Task 12+ adds the Service fields)
type Resources struct{ CPUMilli, MemMiB int }
type Probe struct{ Path string; Port, PeriodS, TimeoutS, FailureThreshold int }
type Probes struct{ Liveness, Readiness, Startup *Probe }
type CanaryStep struct{ WeightPct, PauseS int }
type Rollout struct{ Strategy string /* rolling|canary|blue_green */; MaxSurgePct, MaxUnavailablePct, DrainS int; Steps []CanaryStep }
type KEDATrigger struct{ Bootstrap, Group, Topic string; LagThreshold int; AllowIdle bool }
type Autoscale struct{ Kind string /* hpa|keda */; Min, Max, CPUTargetPct int; KEDA *KEDATrigger }
// flashsale
type KubeSpec struct{ Replicas int; Requests, Limits stack.Resources; Rollout *stack.Rollout; Autoscale *stack.Autoscale; Probes *stack.Probes }
func KubeOf(d Design, box string) (KubeSpec, error)  // defaults per KD1 (25/25 %, probes 10 s/1 s/3, checks process)
type ClusterSpec struct{ Nodes, CPUMilliPerNode, MemMiBPerNode int }
func ClusterOf(d Design) (*ClusterSpec, error)       // nil when no cluster box
type GatewaySpec struct{ ID string; RetryAttempts int; RetryCodes []int; RetryBackoffMS, TimeoutMS int }
func GatewayOf(d Design) (*GatewaySpec, error)
type MeshSpec struct{ Retries, PerTryTimeoutMS, Consecutive5xx, IntervalMS, BaseEjectionMS, MaxConnections, MaxPendingRequests, MaxRequestsPerConnection, Concurrency int }
func MeshOf(d Design) (*MeshSpec, error)
func ChaosEngine(d Design) string                     // "toxiproxy" (default) | "chaos_mesh"
func (d Design) Unsupported(target string) []string   // replaces Unsupported(); "" = docker
```

- `Unsupported(target)`:
  - On Docker, the Kubernetes kinds (`cluster`, `deployment`, `autoscaler`, `health_probes`, `gateway`, `service_mesh`, and `chaos` with engine `chaos_mesh`) each produce `box <id>: kind <k> runs only on the Kubernetes target (--target k8s)` (§7.7).
  - On k8s, those kinds are supported.
  - Topology: P6a's chain, except that the entry box (the one buyers link to) is a `load_balancer` **or** a `gateway`. A gateway may front one load_balancer. Kubernetes boxes attach where P2d puts them, and links to them are ignored by `topologyOK`.
- `AddonsFor` adds:
  - `argo-rollouts` for any canary or blue_green rollout;
  - `keda` for any KEDA autoscale;
  - `chaos-mesh` when the engine is `chaos_mesh`;
  - `ztunnel` when there is a mesh.

  Tasks 18 and 19 add the rest. The result is sorted and unique.

- [ ] **Step 0: Reconcile KD1.** Read P2d's `schema/src/flashsale/design.rs` and its reconciled plan. Write the fixtures in P2d's exact shapes, and put every field path in `kube.go` only. If a KD1 knob does not exist in P2d, apply its KD1 default and list the knob under "Rulings needed".
- [ ] **Step 1: Write the failing tests**

```go
func TestKubeOfDefaults(t *testing.T)    // preset 01 → Replicas 3, Rollout{rolling, 25, 25, 0}, Probes nil, Autoscale nil
func TestKubeOfGroup(t *testing.T)       // group.json → Requests{250,128}, Limits{500,256}, Rollout{rolling, 50, 0, 5}
func TestKubeOfHPA(t *testing.T)         // hpa.json → Autoscale{hpa, 2, 10, 70, nil}
func TestKubeOfProbes(t *testing.T)      // probes.json liveness checks db → Liveness{Path "/readyz", Port 8080, 10, 1, 3}; process → "/healthz"; startup disabled → nil
func TestClusterGatewayMeshChaos(t *testing.T) // fixtures → ClusterSpec{2,1000,2048}; GatewaySpec{ID "gw", 2, [503], 100, 2000}; MeshSpec values; ChaosEngine "chaos_mesh"
func TestUnsupportedByTarget(t *testing.T) // hpa.json: docker → line contains "runs only on the Kubernetes target"; k8s → empty
func TestGatewayEntryTopology(t *testing.T) // buyers→gw→checkout OK on k8s; buyers→gw→lb→checkout OK; buyers→checkout refused (P6a topologyMsg)
func TestAddonsFor(t *testing.T)          // canary.json → contains "argo-rollouts"; mesh.json → "ztunnel"; preset 01 → [envoy-gateway metrics-server]
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/flashsale/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Deployment groups, rolling updates, probes and capacity quota

**Group B — after Task 11.**

**Files:**
- Create: `cli/internal/kube/render/workloads.go`
- Modify: `cli/internal/stack/service.go` (fields `Requests, Limits Resources; Probes *Probes; Rollout *Rollout`), `cli/internal/kube/render/{render.go,render_test.go}`, `cli/internal/flashsale/render.go` (k8s: apply `KubeOf` to checkout; `ClusterOf` → quota), `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: `KubeOf` and `ClusterOf` (Task 11).
- Produces these render rules:
  - Requests and Limits become `cpu: "<m>m"` and `memory: "<n>Mi"`; they replace Task 4's memory and CPU defaults.
  - A rolling `Rollout` becomes `strategy.rollingUpdate {maxSurge: "<p>%", maxUnavailable: "<p>%"}`.
  - `DrainS > 0` becomes `lifecycle.preStop.sleep.seconds: DrainS` with `terminationGracePeriodSeconds: DrainS + 2`. distroless has no shell, so the sleep action is the right one.
  - Probes become `httpGet {path, port}` with `periodSeconds`, `timeoutSeconds` and `failureThreshold`. A set `Readiness` replaces the Health-derived one, and there is no liveness or startup probe unless one is set.
  - `ClusterSpec` becomes a `ResourceQuota` named `failcraft-capacity` with `hard {requests.cpu: "<Nodes×CPU>m", requests.memory: "<Nodes×Mem>Mi"}` (§7.3: fixed nodes plus a quota). Pods beyond it are refused by the ReplicaSet controller (`FailedCreate`).

- [ ] **Step 1: Write the failing tests**

```go
func TestRollingUpdateParams(t *testing.T)   // group.json → maxSurge "50%", maxUnavailable "0%"; preStop sleep 5; terminationGracePeriodSeconds 7
func TestLivenessChecksDB(t *testing.T)      // probes.json → livenessProbe httpGet /readyz:8080 period 10 timeout 1 failureThreshold 3
func TestNoLivenessByDefault(t *testing.T)   // preset 01 → no livenessProbe, no startupProbe
func TestRequestsLimits(t *testing.T)        // requests {cpu "250m", memory "128Mi"}, limits {cpu "500m", memory "256Mi"}
func TestQuotaFromClusterBox(t *testing.T)   // ResourceQuota failcraft-capacity hard requests.cpu "2000m", requests.memory "4096Mi"
func TestDockerIgnoresKubeFields(t *testing.T) // group.json on Docker target → compose has checkout-1..n, no new keys (P6a golden for preset 01 unchanged)
// k8s_test.go (owner only)
func TestK8sLivenessDBRestartStorm(t *testing.T) // probes.json + fault {at_ms 1000, role stock_store, kind down, duration_ms 40000}: every checkout pod restartCount ≥ 1;
    // same with checks process → no restarts ("Liveness probes are dangerous")
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/render/ ./internal/flashsale/`. Expected: FAIL.
- [ ] **Step 3:** Implement, and refresh `preset1.golden.yaml` only if preset 01's output changes. Explain the reason in the report; the expectation is no change.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: HPA and Kubernetes metrics

**Group B — after Task 12.**

**Files:**
- Modify: `cli/internal/stack/service.go` (`Autoscale *Autoscale`), `cli/internal/kube/render/workloads.go` (+ test), `cli/internal/run/{collector.go,run.go,collector_test.go}`, `cli/cmd/failcraft/{kube.go,up.go,kube_test.go}`, `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: `KubeOf().Autoscale` (Task 11); KD2 and KD3.
- Produces:
  - Render: Autoscale `hpa` becomes an `autoscaling/v2 HorizontalPodAutoscaler` named after the service:
    - `scaleTargetRef` is the Deployment, or `argoproj.io/v1alpha1 Rollout` when the strategy is canary or blue_green;
    - `minReplicas`, `maxReplicas`, and `metrics: [{type: Resource, resource: {name: cpu, target: {type: Utilization, averageUtilization}}}]`;
    - **no `behavior` block** (the defaults are the rules the model reproduces, §7.3);
    - the workload omits `spec.replicas`, so a Helm upgrade never resets an HPA-scaled count.
  - `CollectorConfig.KubeGauges func(ctx) (map[string]float64, error)` is called each tick, like `DBGauges`. On Kubernetes it reads, for each group box:
    - `pods_ready{box}` = `status.readyReplicas`;
    - `pods_desired{box}` = `spec.replicas` (from the scale subresource when an HPA exists);
    - `cpu_milli{box}` = the average over that box's pods from `metrics.k8s.io/v1beta1` `PodMetrics` (dynamic client), absent when the API is not ready;
    - `pod_restarts_total{box}`, emitted as a counter delta of Σ `restartCount` since the previous tick, never negative.
  - `up` passes `needMetrics = true` to `EvaluateCluster` when any HPA exists.

- [ ] **Step 1: Write the failing tests**

```go
func TestHPAObject(t *testing.T)            // hpa.json → HPA min 2 max 10, cpu Utilization 70, no behavior; Deployment has no spec.replicas
func TestHPATargetsRollout(t *testing.T)    // hpa.json + canary → scaleTargetRef {apiVersion "argoproj.io/v1alpha1", kind "Rollout", name "checkout"}
func TestKubeGauges(t *testing.T)           // fake: deployment replicas 3 ready 2; pods restartCount 1,2; PodMetrics cpu "100m","300m" → pods_ready 2, pods_desired 3, cpu_milli 200;
    // next tick restartCount 1,4 → pod_restarts_total 2; a pod replaced by one with restartCount 0 → delta 0 (never negative)
func TestRealK8sMetricIDsMatchModel(t *testing.T) // every ID KubeGauges can emit for the KD3 design ∈ the WASI model's metric IDs for that design (union over buckets), like P6a-25
// k8s_test.go (owner only)
func TestK8sHPALagsTheSpike(t *testing.T)   // hpa design (min 1, max 8, cpu 50 %), 60 s spike: first bucket with pods_desired > 1 at t ≥ 15 s; first with pods_ready > 1 at t ≥ 20 s
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/render/ ./internal/run/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 14: Envoy Gateway as the entry

**Group B — after Task 13.**

**Files:**
- Create: `cli/internal/kube/render/gateway.go`
- Modify: `cli/internal/kube/render/render_test.go`, `cli/internal/flashsale/render.go` (k8s: a gateway box makes no container; the next hop loses `Entry`), `cli/internal/kube/access.go` (`WaitGatewayProgrammed`), `cli/cmd/failcraft/up.go`, `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: `GatewayOf` (Task 11); the `envoy-gateway` add-on (Task 3).
- Produces:

```go
func Gateway(ns string, g flashsale.GatewaySpec, backend string) []Manifest // backend: Service of the box the gateway links to
func (c *Cluster) WaitGatewayProgrammed(ctx context.Context, name string, timeout time.Duration) error // Gateway status condition Programmed=True
```

- Objects (field names per Gateway API v1.7 and Envoy Gateway 1.10; confirm them with ctx7):
  - **EnvoyProxy** `failcraft` (`gateway.envoyproxy.io/v1alpha1`) in `ns`: `provider.type: Kubernetes`, `kubernetes.envoyService.type: NodePort`, and `kubernetes.envoyService.patch` setting the port-8080 entry to `nodePort: 30080`.
  - **GatewayClass** `<ns>` (cluster-scoped): `controllerName: gateway.envoyproxy.io/gatewayclass-controller`, `parametersRef` to that EnvoyProxy.
  - **Gateway** `<g.ID>`: `gatewayClassName: <ns>`, listener `http` on port 8080, protocol HTTP.
  - **HTTPRoute** `<g.ID>`:
    - `parentRefs: [<g.ID>]` and `backendRefs: [{name: backend, port: 8080}]`;
    - `timeouts.request: "<TimeoutMS>ms"` when > 0;
    - `retry: {attempts, codes, backoff: "<RetryBackoffMS>ms"}` when attempts > 0.
- `up` waits for `WaitGatewayProgrammed` after `WaitReady`, and passes `needGateway = true` to `EvaluateCluster`.

- [ ] **Step 1: Write the failing tests**

```go
func TestGatewayObjects(t *testing.T)        // gateway.json (buyers→gw→checkout): GatewayClass "failcraft-flashsale" with the controllerName above; EnvoyProxy patch nodePort 30080;
    // HTTPRoute backendRefs [{name "checkout", port 8080}], retry {attempts 2, codes [503], backoff "100ms"}, timeouts.request "2000ms"
func TestGatewayIsTheOnlyEntry(t *testing.T) // no Service of type NodePort in the rendered manifests; no Deployment for "gw"
func TestGatewayFrontsLB(t *testing.T)       // buyers→gw→lb→checkout: backendRefs [{name "lb"}]; Service lb is ClusterIP
func TestWaitGatewayProgrammed(t *testing.T) // fake dynamic: condition Programmed True after 1 s → nil; never → error contains "not programmed"
// k8s_test.go (owner only)
func TestK8sGatewayEntry(t *testing.T)       // gateway.json on preset 01 → run completes; oversold fail (the gateway does not change the race)
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/... ./internal/flashsale/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 15: Argo Rollouts and redeploys

**Group B — after Task 14.**

**Files:**
- Create: `cli/internal/kube/render/rollouts.go`
- Modify: `cli/internal/kube/render/{workloads.go,render_test.go}`, `cli/internal/kube/{access.go,access_test.go}` (`WaitReady` covers Rollouts; `Redeploy`)

**Interfaces:**
- Consumes: `Rollout` (Task 11), `argo-rollouts` add-on.
- Produces:
  - Render: strategy `canary` or `blue_green` produces an `argoproj.io/v1alpha1 Rollout` named after the service, with the same selector and pod template as the Deployment would have, and no Deployment.
    - canary: `strategy.canary {maxSurge, maxUnavailable, steps: [{setWeight: w}, {pause: {duration: "<s>s"}}…]}`.
    - blue_green: `strategy.blueGreen {activeService: <name>, previewService: <name>-preview, autoPromotionEnabled: true, scaleDownDelaySeconds: 30}`, plus a Service `<name>-preview`.
    - Without a traffic router, the canary weight is a replica ratio.
  - `func (c *Cluster) Redeploy(ctx context.Context, workload string) error` merge-patches `spec.template.metadata.annotations["failcraft.dev/redeploy"] = <RFC3339Nano now>` on the Deployment, or else on the Rollout (dynamic client). A name that matches neither errors.
  - `WaitReady` also lists Rollouts (via dynamic, when the CRD is served) and uses `status.readyReplicas` against `spec.replicas`.

- [ ] **Step 1: Write the failing tests**

```go
func TestCanaryRollout(t *testing.T)     // canary.json steps [{20,30},{50,30}] → steps [{setWeight 20},{pause {duration "30s"}},{setWeight 50},{pause {duration "30s"}}]; no Deployment "checkout"
func TestBlueGreenRollout(t *testing.T)  // activeService "checkout", previewService "checkout-preview"; Service "checkout-preview" rendered
func TestRedeployPatchesTemplate(t *testing.T) // fake clientset Deployment → annotation present; fake dynamic Rollout → annotation present; "nope" → error contains "nope"
func TestWaitReadyIncludesRollouts(t *testing.T) // Rollout ready 1/2 → error names "rollout/checkout 1/2"
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/...`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 16: Faults on Kubernetes (API faults and Chaos Mesh)

**Group B — after Task 15.**

**Files:**
- Create: `cli/internal/faults/kube.go`, `cli/internal/faults/chaos.go`, `cli/internal/faults/kube_test.go`
- Modify: `cli/internal/faults/faults.go` (+ `faults_test.go`), `cli/cmd/failcraft/{run.go,ui.go,kube.go}`, `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: the fault type from KA2 (P6a `faults.Fault`, or P6b's successor); `kube.Cluster`, `Redeploy` (Task 15); `ChaosEngine` (Task 11).
- Produces:

```go
// Fault gains: Replicas *uint32 `json:"replicas,omitempty"`; LossPct uint32 `json:"loss_pct,omitempty"`
// New role "checkout": the checkout group. Target gains Workloads []string (k8s workload names) and Selector string ("app.kubernetes.io/name=<box>")
type Capabilities struct{ Kube, ChaosMesh bool }
func Validate(fs []Fault, targets map[string]Target, caps Capabilities) error // signature change; P6a callers pass Capabilities{}
// Executor gains: Kube *kube.Cluster; ChaosMesh bool
```

- On Kubernetes (`x.Kube != nil`):

  | Kind | Applies | Reverts |
  | --- | --- | --- |
  | `kill` | delete the target's pods with grace 0 | nothing (controllers recreate them) |
  | `restart` | delete them with default grace | nothing |
  | `scale` | set the workload's replicas (scale subresource) to `*Replicas` | restore the previous count |
  | `cordon` | cordon the nodes running target pods | uncordon them |
  | `deploy` | `Redeploy` | nothing |
  | `pause` | Chaos Mesh `PodChaos` `{action: pod-failure, mode: all, selector.labelSelectors: {app.kubernetes.io/name: <box>}, duration: "<d>ms"}` | delete the CR |
  | `loss` | `NetworkChaos` `{action: loss, mode: all, selector, loss: {loss: "<pct>"}, duration}` | delete the CR |
  | `partition` | `NetworkChaos` `{action: partition, direction: both, selector: checkout pods, target: {mode: all, selector: target pods}, duration}` | delete the CR |

  Every Chaos Mesh CR is labelled `dev.failcraft.sim` and created in the release namespace.
- Validation:
  - Without `caps.Kube`, `scale`, `cordon`, `deploy`, `loss` and `partition` error `kind <k> needs --target k8s`.
  - With `Kube` but without `ChaosMesh`, `pause`, `loss` and `partition` error `kind <k> on Kubernetes needs the chaos box with engine chaos_mesh`.
  - Ranges: `loss_pct` in 1..100; `scale` needs `replicas` set, in 0..100; `deploy` targets the role `checkout` only.
- `Cleanup` on Kubernetes deletes every CR labelled for this sim, uncordons the nodes it cordoned, and restores every scale it changed.
- The P6a Docker paths are unchanged.

- [ ] **Step 1: Write the failing tests**

```go
func TestK8sKillDeletesPods(t *testing.T)        // fake pods pg-0 → deleted, GracePeriodSeconds 0; AppliedFault kind "kill"
func TestK8sScaleRevertsToPrevious(t *testing.T) // checkout replicas 3 → scale 1 → revert → 3
func TestK8sCordonAndUncordon(t *testing.T)      // the node of the target pod gets Unschedulable true, then false
func TestK8sDeployRedeploys(t *testing.T)        // annotation failcraft.dev/redeploy set on checkout
func TestChaosMeshPauseCreatesPodChaos(t *testing.T) // fake dynamic: PodChaos spec.action "pod-failure", mode "all", labelSelectors {"app.kubernetes.io/name":"pg"}, duration "5000ms"; revert deletes it
func TestChaosMeshLossAndPartition(t *testing.T) // NetworkChaos loss.loss "30"; partition direction "both", target selector pg
func TestValidateK8sKinds(t *testing.T)          // Capabilities{} + scale → "needs --target k8s"; {Kube} + pause → "chaos_mesh"; loss_pct 0 and 101 → errors; deploy on stock_store → error
func TestCleanupRemovesChaosObjects(t *testing.T) // after a cancelled run: no labelled PodChaos or NetworkChaos left; nodes uncordoned; checkout replicas restored to 3
// k8s_test.go (owner only)
func TestK8sDeployAtPeakDipsCapacity(t *testing.T) // group.json (maxUnavailable 25 %, replicas 4) + {at_ms 2000, role checkout, kind deploy}: some bucket after 2 s has pods_ready < 4
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/faults/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement. Set `ChaosMesh` from `st.Kube.Addons` containing `chaos-mesh`. Mark `scale` with `// ponytail: an HPA on the same workload can fight a scale fault; reverts restore the pre-fault count`.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS; P6a's fault tests pass with `Capabilities{}`.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 17: Istio ambient service mesh

**Group B — after Task 16.**

**Files:**
- Create: `cli/internal/kube/render/mesh.go`
- Modify: `cli/internal/kube/render/render_test.go`, `cli/internal/kube/access.go` (`LabelNamespace`), `cli/internal/flashsale/{render.go,nginx.go}`, `cli/cmd/failcraft/up.go`, `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: `MeshOf` (Task 11); the add-ons `ztunnel` and its requirements; `EvaluateKube` `Mesh` (Task 6).
- Produces:
  - `func (c *Cluster) LabelNamespace(ctx context.Context, labels map[string]string) error` merge-patches the release namespace.
  - Render, with a mesh:
    - a waypoint `Gateway` named `waypoint` with `gatewayClassName: istio-waypoint` and listener `{name: mesh, port: 15008, protocol: HBONE}`;
    - for each HTTP service (checkout, payment), a `DestinationRule` with `trafficPolicy.connectionPool {tcp.maxConnections, http.http1MaxPendingRequests, http.maxRequestsPerConnection}` and `outlierDetection {consecutive5xxErrors, interval: "<ms>ms", baseEjectionTime: "<ms>ms"}`;
    - a `VirtualService` for the checkout host with `retries {attempts, perTryTimeout: "<ms>ms", retryOn: "5xx,reset,connect-failure"}`;
    - waypoint concurrency set from `Concurrency` through the waypoint's proxy-config annotation (confirm the mechanism with ctx7).
  - With a mesh, nginx targets the **ClusterIP Service** `checkout.<ns>.svc.cluster.local:8080` without `resolve`. Mesh policies apply to Service-addressed traffic; the LB algorithm then has no effect, and the inspector text in P2d says so.
  - `up`, when the design has a mesh, runs `LabelNamespace({istio.io/dataplane-mode: ambient, istio.io/use-waypoint: waypoint})` after the add-ons and before `Apply`, and sets `KubeFacts.Mesh`.

- [ ] **Step 1: Write the failing tests**

```go
func TestMeshObjects(t *testing.T)        // mesh.json → Gateway "waypoint" class istio-waypoint port 15008 HBONE; DestinationRule "checkout" maxConnections, outlier consecutive5xxErrors etc. from MeshSpec;
    // VirtualService retries {attempts 2, perTryTimeout "500ms", retryOn "5xx,reset,connect-failure"}
func TestMeshLBUsesClusterIP(t *testing.T) // nginx contains "server checkout.failcraft-flashsale.svc.cluster.local:8080;" and no " resolve;"
func TestMeshLabelsNamespace(t *testing.T) // fake clientset namespace gets both labels
func TestUpMeshNeedsFullProfile(t *testing.T) // up --target k8s with mesh.json, lean → exit 2, kind not called
// k8s_test.go (owner only, --profile full)
func TestK8sMeshRetriesAmplify(t *testing.T) // mesh retries 2, fakepay error knob via /admin/config: Σ requests_total{box="checkout"} > Σ requests_total{box="buyers"}
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/... ./internal/flashsale/ ./cmd/failcraft/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 18: CloudNativePG for replicated Postgres

**Group C — after Task 17 and P2b (KB1).**

**Files:**
- Create: `cli/internal/kube/render/cnpg.go`
- Modify: `cli/internal/images/images.json` (+ `images_test.go`; entry `cnpg-postgres`, then `go run ./cmd/pin-images -only cnpg-postgres`), `cli/internal/flashsale/{render.go,design.go}` (`AddonsFor` adds `cloudnative-pg`), `cli/internal/kube/render/render_test.go`, `cli/cmd/failcraft/kube.go`, `cli/internal/faults/kube.go`, `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: the postgres box `read_replicas` (KB1); `flashsale.Migrate` (D10).
- Produces:
  - On k8s with `read_replicas ≥ 1`, the postgres box renders a `postgresql.cnpg.io/v1 Cluster` named after the box, instead of a StatefulSet:
    - `instances: 1 + read_replicas`, `imageName` = `images.Resolve("cnpg-postgres")` (tag `ghcr.io/cloudnative-pg/postgresql:18-standard`, licence PostgreSQL, digest-pinned);
    - `postgresql.parameters {max_connections: "<n+3>", superuser_reserved_connections: "3"}`;
    - `storage.size: 1Gi`, and `resources.limits.cpu` from `cpu_cores`;
    - `bootstrap.initdb.postInitSQLRefs.secretRefs: [{name: <id>-init, key: init.sql}]`, plus a Secret `<id>-init` holding `CREATE ROLE failcraft LOGIN SUPERUSER PASSWORD '<PGSuper>'; CREATE DATABASE failcraft OWNER failcraft;`. `PGSuper` must be hex, or rendering errors.
  - The Toxiproxy upstream for that store is `<id>-rw:5432`.
  - The forward target (in `up` and in `kubeStackDeps` / `Reconnect`) is the pod matching `cnpg.io/cluster=<id>,cnpg.io/instanceRole=primary`.
  - New fault kind `failover` (role `stock_store`, Kubernetes with CNPG only): delete the primary pod with grace 0. CNPG promotes a replica, and `Reconnect` follows it.

- [ ] **Step 0: Reconcile KB1** against P2b's landed postgres box; adapt only the field read in `flashsale`.
- [ ] **Step 1: Write the failing tests**

```go
func TestCNPGCluster(t *testing.T)            // read_replicas 2 → Cluster instances 3, imageName == the pinned ref, parameters max_connections "103", postInitSQLRefs secret "pg-init"; no StatefulSet "pg"
func TestCNPGInitSecretIsHexOnly(t *testing.T) // PGSuper "x'; DROP" → error
func TestToxiproxyUpstreamUsesRW(t *testing.T) // toxiproxy config upstream "pg-rw:5432"
func TestPrimarySelector(t *testing.T)         // fake pods pg-1 (replica), pg-2 (primary) → forward called with "pg-2"
func TestFailoverDeletesPrimary(t *testing.T)  // fault failover → pg-2 deleted grace 0; on Docker → "needs --target k8s"
// k8s_test.go (owner only)
func TestK8sCNPGFailover(t *testing.T)         // read_replicas 1 + failover at 2 s → run completes, every check evaluated, Reconnect used the new primary
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/render/ ./internal/faults/ ./cmd/failcraft/ ./internal/images/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 19: Strimzi Kafka and KEDA

**Group C — after Task 18, P2b and P6c (KB2).**

**Files:**
- Create: `cli/internal/kube/render/strimzi.go`
- Modify: `cli/internal/stack/service.go` (Autoscale `keda` already typed), `cli/internal/kube/render/{workloads.go,render_test.go}`, `cli/internal/flashsale/{render.go,design.go}` (`AddonsFor` adds `strimzi`), `cli/e2e/k8s_test.go`

**Interfaces:**
- Consumes: the Kafka box and the worker service as P2b and P6c landed them (KB2), and P6c's Docker rendering of both.
- Produces:
  - On k8s, the Kafka box renders Strimzi objects instead of a container (`kafka.strimzi.io/v1beta2`; confirm with ctx7):
    - `Kafka` `<id>` with annotations `strimzi.io/node-pools: enabled` and `strimzi.io/kraft: enabled`, and listener `plain` on port 9092, `tls: false`;
    - `KafkaNodePool` `<id>-pool` with `roles: [controller, broker]`, `replicas: 1` and `storage.type: ephemeral`;
    - one `KafkaTopic` per topic, with the box's `partitions`.
  - The worker's and checkout's bootstrap address becomes `<id>-kafka-bootstrap:9092`.
  - Autoscale `keda` renders a `keda.sh/v1alpha1 ScaledObject` (no HPA):
    - `scaleTargetRef` is the worker Deployment, with `minReplicaCount: Min` (0 allowed) and `maxReplicaCount: Max`;
    - `triggers: [{type: kafka, metadata: {bootstrapServers, consumerGroup, topic, lagThreshold: "<n>", allowIdleConsumers: "<bool>"}}]`.

- [ ] **Step 0: Reconcile KB2** against P2b's and P6c's landed shapes; adapt only the field reads and the bootstrap rewrite.
- [ ] **Step 1: Write the failing tests**

```go
func TestStrimziObjects(t *testing.T)     // Kafka with both annotations; KafkaNodePool roles [controller broker] replicas 1 ephemeral; KafkaTopic partitions 6; no Deployment for the kafka box
func TestKEDAScaledObject(t *testing.T)   // scaleTargetRef worker; minReplicaCount 0; trigger metadata lagThreshold "10", allowIdleConsumers "false"; no HPA "worker"
func TestBootstrapRewritten(t *testing.T) // worker config bootstrap "q-kafka-bootstrap:9092"
// k8s_test.go (owner only)
func TestK8sKEDAPartitionCeiling(t *testing.T) // partitions 3, max 10, backlog → pods_desired{box="worker"} never > 3; scale-from-zero: first ready worker after the first message
```

- [ ] **Step 2:** Run `cd cli && go test -race ./internal/kube/render/ ./internal/flashsale/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `make go-test go-lint go-vet-k8s`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Owner verification (not an agent task)

After each group:

- A3, B and C: the owner runs `make k8s-it` on the laptop (OrbStack), and `--profile full` tests on a 32 GB machine.
- After C: the owner runs the nightly workflow by `workflow_dispatch`.

Failures go back to the controller as fix tasks. Agents never run these.

## Self-review

- **Spec coverage:**

  | Spec requirement | Task |
  | --- | --- |
  | §6.3 / §8.7 kind auto-create | 2, 8 |
  | Context guard (§8.7, §10), tightened per K3 | 1 |
  | Helm rendering (§8.7) | 3, 4 |
  | metrics-server and HPA (§7.3) | 3, 13 |
  | Probes | 12 |
  | Rolling updates | 12, 16 (`deploy`) |
  | Envoy Gateway | 14 |
  | KEDA | 19 |
  | Argo Rollouts | 15 |
  | Chaos Mesh, and Kubernetes API faults (§8.7 Faults) | 16 |
  | Istio ambient (full profile only) | 17 |
  | CloudNativePG | 18 |
  | Strimzi | 19 |
  | Preflight list (§8.7): metrics API, Gateway, default StorageClass, allocatable RAM, cgroup v2 | 6 |
  | Laptop profiles | 6, 8 |
  | ResourceQuota stand-in for node autoscalers (§7.3) | 12 |
  | Kubernetes-only boxes are model-only elsewhere (§7.7) | 11 |
  | kind CI job (§9) | 10 |
  | Migrations reused (P6a D10) | 8, 18 |

  Gaps by design: BYO clusters (K3), cloud-provider-kind (K4) and image-digest pins inside charts (K6). All three are ruling candidates.
- **Step scan:** every test step names its tests and assertions, every code step a signature and the values, and every command its expected result. KD1, KB1 and KB2 are left open on purpose and confined to a Step 0 that edits one file.
- **Type consistency:** these names are used identically across tasks:
  - `kube.Cluster`, `Open`, `LiveKubeconfig` and `Manager.Live`;
  - `ReadyPods`, `PodProxyURL`, `ServiceProxyURL`, `PortForward`, `WaitReady`, `Redeploy`, `LabelNamespace` and `WaitGatewayProgrammed`;
  - `stack.Resources`, `Probes`, `Rollout` and `Autoscale` (typed in Task 11; Service fields added in Tasks 12, 13 and 19);
  - `addons.DefaultAddons` and `Order`/`Install`; `flashsale.AddonsFor`, `KubeOf` and `Unsupported(target)`; `faults.Capabilities`.
- **Review Focus:** each of the five lines has a test in its owning task.
- **Proportion:** the plan holds signatures, rules and test assertions; there is no function body except the regexp, the nginx directives and the SQL text, which the spec or the design fix.
