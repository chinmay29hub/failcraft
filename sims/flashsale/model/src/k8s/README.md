# model/src/k8s

Modelled Kubernetes control plane (not a real cluster).

- `mod.rs` - entry. `topo.rs` - validation and topology of cluster/deployment boxes. `pods.rs` - pod lifecycle, node binding, startup, endpoints. `cluster.rs` - node binder, node autoscaler, CrashLoopBackOff.
- `hpa.rs` (HPA maths), `autoscale.rs` (CPU sampling), `keda.rs` (queue-driven scaling), `rollout.rs` (rolling updates, Argo canary and blue-green traffic and surge pods), `probes.rs` (liveness/readiness), `mesh.rs` (sidecars, outlier detection, retries), `chaos.rs` (link faults, pod kill).

Real counterpart: the CLI's Kubernetes rendering in `cli/internal/kube/`. Tests: `tests/k8s_*.rs`.
