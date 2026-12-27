# kube - the only Kubernetes client in the repo

Creates and talks to failcraft's own kind cluster and nothing else. Everything else obtains cluster access through `kube.Open(ctx, home, cluster, namespace, live)`.

| File | What |
| --- | --- |
| `guard.go` | `ValidateName`, `ContextName`, `Check`: name `failcraft-[a-z0-9-]*` (max 42), exactly one context `kind-failcraft-*`, https loopback server, client-certificate auth only; rejects insecure TLS, proxies, server-name overrides, exec/auth-provider plugins |
| `paths.go` | `KubeconfigPath` (`<FAILCRAFT_HOME>/kube/<cluster>.kubeconfig`, 0700/0600, no symlink, never `~/.kube`), `Isolate` (clears `KUBECONFIG` and `HELM_*`) |
| `cluster.go` | `Cluster`, `Open` |
| `access.go` | `ReadyPods`, `WaitReady` for workloads |
| `gateway.go` | `WaitGatewayProgrammed` |
| `getter.go` | `RESTClientGetter` for Helm from the in-memory config (no kubeconfig file, no env) |
| `static_test.go` | Untagged test `TestNoAmbientKubeAccess` (also checks that `//go:build k8s` tests call `k8sit.Setup`): no ambient kubeconfig loaders, cluster CLI names or credential keychains in `cli/` and `services/` |
| `kind/`, `helm/`, `render/`, `k8sit/` | See their READMEs: [kind](kind/README.md), [helm](helm/README.md), [render](render/README.md), [k8sit](k8sit/README.md) |

## Test

```sh
cd cli && go test -race ./internal/kube/...
make go-vet-k8s    # compiles the //go:build k8s code, runs nothing
make k8s-it        # OWNER ONLY: real kind cluster
```

Gotchas: no bring-your-own cluster, no `--kube-context`; never run `kubectl`/`gcloud` or read `~/.kube`; the only credentialed pull is Docker's (`kind create` may pull `kindest/node`).
