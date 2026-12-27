# addons - pinned Kubernetes add-on catalogue

`Load()` returns the `Catalogue` (name -> `Addon`) from the embedded `addons.json`: chart source and version, the sha256 of the chart `.tgz`, recorded images.

| File | What |
| --- | --- |
| `addons.json` | Generated catalogue; refresh with `cd cli && go run ./cmd/pin-charts` (public HTTPS/OCI, anonymous). Do not hand-edit digests |
| `addons.go` | `Addon`, `Catalogue`, `Load` |
| `fetch.go` | `Fetch(ctx, cacheDir, addon, http client)` (verifies the sha256), `Sum`, `GetHTTPS` (size-limited), `ChartLayerOf` (OCI) |

`kube/helm` installs what is fetched here.

```sh
cd cli && go test -race ./internal/addons    # addons_test.go, fetch_test.go
```

Gotchas: `traefik` requires `envoy-gateway` because that chart ships the Gateway API CRDs; `argo-rollouts` and `traefik` are installed by `kube up` only when a design uses a canary/blue_green rollout or `gateway.tech: traefik`. Anonymous access only; a sha256 mismatch is a hard failure.
