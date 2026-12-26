# kube/render - stack -> Kubernetes objects

`Render(ns, sim, svcs)` / `RenderWithCapacity` turn target-neutral `stack.Service`s into `Manifest`s; `YAML(ms)` serialises them and `Chart(release, version, ms)` packages a Helm chart. Nothing here talks to a cluster.

| File | What |
| --- | --- |
| `render.go` | `Manifest`, `Render`, `RenderWithCapacity`, `YAML` |
| `workloads.go` | Pod specs, resources, probes, quota (`CapacityQuota`) |
| `autoscale.go` | CPU HPA; KEDA `ScaledObject` on RabbitMQ queue length |
| `rollouts.go` | Argo Rollouts (canary, blue_green) replacing a Deployment |
| `gateway.go` | Envoy Gateway / Traefik gateway objects (`Gateway`, `GatewayTraefik`) |
| `mesh.go` | Istio ambient objects (`Mesh`, `MeshNotes`) |
| `chaos.go` | Chaos Mesh objects from `flashsale.ChaosSpec` (`Chaos`) |
| `cnpg.go` | CloudNativePG `Cluster` plus its init-SQL Secret |
| `chart.go` | Helm chart assembly |
| `testdata/preset1.golden.yaml` | Golden render of preset 1 |

## Test

```sh
cd cli && go test -race ./internal/kube/render    # render, autoscale, rollouts, gateway, mesh, workloads, catalogue_p9 tests
```

Gotchas: change the golden only with the renderer; known shortcuts are marked `shortcut:` in code (e.g. canary weight is a replica ratio without a traffic router).
