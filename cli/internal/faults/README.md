# faults - injecting the fault timeline into a real run

Turns a scenario's `faults` (`FromScenario`) and the design's chaos boxes (`FromChaos`) into `Fault`s, checks them against the target's `Capabilities` (`Validate`), and an `Executor` applies them at `at_ms`. Kinds seen in the code: latency, down, pause, kill, restart, failover, deploy (Docker); loss, scale, cordon, partition, chaos (Kubernetes only).

| File | What |
| --- | --- |
| `faults.go` | `Fault`, `Target`, `TargetsFor` (role -> proxies and Compose services), `FromScenario`, `Validate`, `Executor` |
| `toxiproxy.go` | `Toxiproxy` HTTP-API client: `AddLatency`, `SetEnabled`, `SetUpstream`, `Reset` |
| `chaos.go` | `FromChaos`: chaos boxes -> timeline faults |
| `patroni.go` | `KillPatroniLeader` for the Patroni failover design |
| `kube.go` | `Capabilities{Kube, ChaosMesh}`, `KubeTargets` (role -> workload), scale/cordon with annotation-based restore and `cleanupKube`, `PrimarySelector` (CloudNativePG) |

## Test

```sh
cd cli && go test -race ./internal/faults    # faults, kube, patroni, toxiproxy tests; no build tag
```

Gotchas: acts only on failcraft's own containers or kind cluster; Toxiproxy's admin API is unauthenticated on a random 127.0.0.1 port; with an own Postgres only latency and down (through its proxy) are allowed.
