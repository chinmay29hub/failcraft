# cmd/pin-charts

Maintainer tool: for each add-on in `internal/addons/addons.json` it resolves the chart version (exact or a range like `1.10.x`), records the chart `.tgz` source and sha256, and renders the chart client-only to record its images. Reaches public HTTPS chart repos and OCI registries anonymously (ruling P8-3); never loads a kubeconfig (fake KubeClient).

```sh
cd cli && go run ./cmd/pin-charts [-only name] [-file internal/addons/addons.json]
cd cli && go test ./cmd/pin-charts
```

Review the JSON diff before committing.
