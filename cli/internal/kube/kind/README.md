# kube/kind - failcraft's own kind clusters

`New(home)` returns a `Manager` with `Exists`, `Ensure(ctx, Spec)` (create or reuse) and `Delete`; a `realProvider` wraps the kind library (create, list, kubeconfig, load images). Cluster names are `failcraft-*` only and the kubeconfig is written to `<FAILCRAFT_HOME>/kube/<cluster>.kubeconfig` and nowhere else.

| File | What |
| --- | --- |
| `kind.go` | `Manager`, provider wrapper |
| `config.go` | `Spec`; profile "lean" (1 control-plane) or "full" (+2 workers); API server and entry NodePort mapped to loopback only (`Config`, `FreePort`) |
| `kind_test.go`, `kind_k8s_test.go` | Unit tests; the second is `//go:build k8s` (live) |

```sh
cd cli && go test -race ./internal/kube/kind
make go-vet-k8s
```

Gotchas: live tests need the `k8s` tag, `FAILCRAFT_K8S_IT=1` and a terminal that is not automated (`k8sit`); names are validated by `kube.ValidateName`.
