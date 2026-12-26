# kube/k8sit - harness for live Kubernetes tests

`Setup(t)` is the first call of every `//go:build k8s` test (the static test in `kube/` enforces it). It is owner-only (rulings P8-4, P8-5): it skips unless `FAILCRAFT_K8S_IT=1` and the run is not inside Claude Code (`CLAUDECODE` unset).

| File | What |
| --- | --- |
| `k8sit.go` | `Setup`, `Env` |
| `home.go` | Moves HOME to a temp dir and fails if a `.kube` appears there (no fallback to default kubeconfigs) |
| `home_test.go` | Unit tests |

```sh
make go-vet-k8s   # safe: compile check only
make k8s-it       # owner only: real kind cluster, up to 60 min
```

Nightly equivalent: `.github/workflows/k8s.yml` (manual dispatch while the cron is disabled).
