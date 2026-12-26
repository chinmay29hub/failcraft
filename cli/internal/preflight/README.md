# preflight - can this machine run the design?

`Gather` (asks Docker) then the pure `Evaluate(Facts, services, images)` give a `Report` of `Item`s at a `Level`, including memory headroom for the CLI (`HeadroomMiB`, measured on an M1 Pro with OrbStack 8 GiB). Refuses with a plain message instead of half-starting a stack.

| File | What |
| --- | --- |
| `preflight.go` | `Facts`, `Gather`, `Evaluate`, `Report` for the Docker target |
| `kube.go` | `--target k8s`: `KubeFacts`/`EvaluateKube` (kind node and add-on memory), `GatherCluster`/`EvaluateCluster` (metrics, gateway) |

```sh
cd cli && go test -race ./internal/preflight    # no build tag
./bin/failcraft doctor flashsale
```

Gotchas: reads Docker facts, and for k8s only failcraft's own cluster through `kube.Cluster`; opt-in technologies are reported, never silently started.
