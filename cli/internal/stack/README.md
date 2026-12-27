# stack - target-neutral description of a running design

| File | What |
| --- | --- |
| `service.go` | `Service`, `Health`, `File`, `Volume`, `Secrets` (`NewSecrets`) |
| `kube.go` | Kubernetes-facing fields: `KubeWorkload`, `Resources`, `Probe(s)`, `Rollout`, `Autoscale` |
| `compose.go` | `RenderCompose(project, services)` for the Docker target (Kubernetes rendering is `kube/render`) |
| `state.go` | `State`, `KubeState` persisted as `stack.json`; `Home` (`$FAILCRAFT_HOME`, default user config dir, 0700), `ProjectName`, `CheckProject`, `Dir` |

Built by `flashsale`, used by `run`, `faults`, `server`, `calibrate`, `preflight`.

```sh
cd cli && go test -race ./internal/stack    # compose_test.go, state_test.go
```

Gotchas: state may hold resolved credentials (own Postgres), written mode 0600; sim ids and project names are validated so they stay inside the home dir.
