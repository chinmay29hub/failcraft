# Tech research: compute, orchestration, resilience (2026-11-29)

Condensed from research agent report. [U] = unverified. RAM mostly estimates.

## Shortlist
| Category | Default | Alternatives |
|---|---|---|
| Local k8s | **kind v0.33** + cloud-provider-kind + metrics-server (upstream fidelity; Docker Desktop's k8s uses kind) | k3d v5.9 (low RAM, bundles Traefik/servicelb/metrics-server; less upstream-faithful); BYO: OrbStack (proprietary), Docker Desktop, Rancher Desktop, Colima, minikube |
| Autoscaling | **HPA** (modelled exactly) + metrics-server | **KEDA** (Kafka lag; CNCF graduated); VPA, Cluster Autoscaler, Karpenter model-only |
| Probes | correct liveness/readiness/startup + "bad probe" toggles | — |
| Resilience | client libs: **failsafe-go** (Go); resilience4j / Alibaba Sentinel (Java) | **Istio ambient** (optional mesh box, heavy); Linkerd later (no OSS stable artifacts since 2.15) |
| Deploy | **RollingUpdate** | **Argo Rollouts** v1.10 canary / blue-green |
| Chaos | **Toxiproxy** | **Chaos Mesh** 2.8 (k8s only; set containerd socket path for kind/k3d); Chaos Toolkit later |
| Runtime | **Go + pgx v5** (Mercado Libre: 70k req/machine in 20MB) | **Java Spring Boot 4 virtual threads + HikariCP** or Quarkus 4 (second implementation, later) |
| Saga | none (DB tx + outbox) | **Temporal** dev server (optional "Order Saga" box; MIT) |
| Skip | Cilium mesh, LitmusChaos (MongoDB/Bitnami, non-ARM), kube-monkey, Cadence, Conductor | |

## CLI preflight checks for any cluster
metrics API (`kubectl top`), LoadBalancer/Gateway available, default StorageClass, allocatable RAM, cgroup v2. Ingress via Gateway API (ingress-nginx retired).

## Behaviours worth modelling
- **HPA** (k8s docs): 15s loop, 10% tolerance; scale-up no stabilization, max(+100%, +4 pods)/15s; scale-down uses max recommendation over 300s; unready pods count 0% on scale-up; no requests → HPA inert; Resource metric sums containers (sidecar dilution) vs ContainerResource. metrics-server scrape 15s.
- **Capacity lead time**: metric age (≥15s) + loop wait (≤15s) + pod startup (scheduling, image pull — 93% median of startup when bandwidth-limited — app init/JIT warm-up, readiness). Upstream pod-startup SLO 5s p99 excl. image pull.
- **KEDA Kafka**: replicas capped at partition count unless allowIdleConsumers; lagThreshold 10; scale-from-zero cold start.
- **Probes**: liveness checking DB → one DB hiccup restarts all pods; restarts ≥30s push load to remaining pods; PDBs not respected by probes; defaults period 10s/timeout 1s/failureThreshold 3; CrashLoopBackOff 10s→300s.
- **Rolling update**: maxSurge/maxUnavailable 25%; capacity dip; new ReplicaSet smaller than HPA-scaled old one; preStop drain.
- **Mesh**: retries, outlier ejection, connection-pool limits; sidecar concurrency limit not scaling.
- **Retry amplification** (Uber 2026): 1 retry/hop → 8× at depth 3; 10% retry budget/hop compounds to 1.33×; error ownership cut storm depth 25→3.
- **Java**: virtual-thread pinning deadlock (Netflix; fixed JDK 24 JEP 491); virtual threads remove thread-pool backpressure → HikariCP choke point (pool 2048→96 took ~100ms→~2ms); JIT warm-up vs readiness/HPA.
- **Temporal**: task-queue backlog / schedule-to-start latency; worker slot saturation; default unlimited activity retries [U]; persistence DB load.
- **Node autoscalers** (model): Karpenter ~45–90s/node, Cluster Autoscaler 3–5 min (vendor figures). Real mode imitates via fixed nodes + ResourceQuota → Pending pods.

## Incident scenarios (new story material)
- **GitHub 2026-08-17**: service-mesh sidecar hit concurrency limit, didn't scale; LB flow limits exhausted; latent client retry bug amplified traffic; 56% edge requests errored/lagged. https://github.blog/news-insights/company-news/github-availability-report-august-2026/
- **GitHub 2026-08-06**: routine deploy briefly reduced pods → exhausted headroom → sidecar CPU throttling + OOM cascade. (same report)
- **Zalando Black Friday**: raising min replicas 6→60 overloaded Cassandra with connections; deploy at peak started new version with 4 instances vs 6 old → overload. https://www.infoq.com/presentations/scalability-zalando/
- **Shopify BFCM**: disables default autoscaling, over-provisions; BFCM 2023 peak 58M req/min app servers, 19M DB queries/s. https://logz.io/blog/scaling-platform-engineering-shopify-blueprint/
- **Uber retry storms 2026**: https://www.uber.com/us/en/blog/protecting-against-retry-storms/
- **Liveness probes are dangerous** (Zalando, Henning Jacobs): https://srcco.de/posts/kubernetes-liveness-probes-are-dangerous.html

## RAM (estimates)
- Base: Docker VM 1–2 GB + 3-node kind ~1–1.5 GB.
- Add-ons: metrics-server ~50MB; KEDA ~0.2–0.3GB; Argo Rollouts ~0.15GB; Chaos Mesh ~0.3GB; Istio ambient ~0.5–1GB; Temporal dev ~0.2–0.3GB.
- Go pods ~30–80MB each; Spring Boot pods ~300–500MB each.
- **Lean profile** (1-node kind, Go services, Postgres, Redis, otel-lgtm) ≈ 5–7 GB → 16 GB laptop (Docker VM 8–10 GB).
- **Full profile** (3 nodes, Istio, KEDA, Rollouts, Chaos Mesh, Kafka, Temporal, JVM) ≈ 10–14 GB → 32 GB laptop.
- Run load generator outside cluster. Check WSL2 memory cap on Windows.

## Key sources
- kind ingress / cloud-provider-kind: https://kind.sigs.k8s.io/docs/user/ingress/
- k3s packaged components: https://docs.k3s.io/installation/packaged-components
- OrbStack k8s: https://docs.orbstack.dev/kubernetes/
- HPA: https://kubernetes.io/docs/tasks/run-application/horizontal-pod-autoscale/
- KEDA Kafka scaler: https://keda.sh/docs/2.21/scalers/apache-kafka/ ; adopters: https://keda.sh/community/
- In-place resize GA (1.35): https://kubernetes.io/blog/2025/12/19/kubernetes-v1-35-in-place-pod-resize-ga
- Istio ambient GA: https://istio.io/latest/blog/2024/ambient-reaches-ga/
- Linkerd releases: https://linkerd.io/releases/
- failsafe-go: https://failsafe-go.dev/ ; Alibaba Sentinel: https://github.com/alibaba/Sentinel
- Netflix virtual threads: https://netflixtechblog.com/java-21-virtual-threads-dude-wheres-my-lock-3052540e231d
- HikariCP pool sizing: https://github.com/brettwooldridge/HikariCP/wiki/About-Pool-Sizing
- Mercado Libre Go: https://go.dev/solutions/mercadolibre
- Argo Rollouts: https://github.com/argoproj/argo-rollouts/releases
- Temporal users: https://temporal.io/in-use ; dev server: https://docs.temporal.io/develop/run-a-development-server
