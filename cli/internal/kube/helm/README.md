# kube/helm - Helm v4 SDK installs

`New(cluster)` returns a `Runner` that installs charts into failcraft's kind cluster (`NewMemory()` is the in-memory variant for tests). It never builds Helm's `pkg/cli` settings, so it reads no `HELM_*` variable and no kubeconfig: the cluster comes from `kube.Open` only (via `Cluster.RESTClientGetter`). Charts come from `internal/addons` (sha256-verified) and `kube/render`'s `Chart`.

```sh
cd cli && go test -race ./internal/kube/helm    # helm_test.go
```

Gotcha: anonymous chart and registry access only.
