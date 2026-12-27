# images - pinned container images

Every third-party image real mode may run, by tag and index digest, with per-platform download sizes (`Sizes`, used by preflight's size estimate).

| File | What |
| --- | --- |
| `images.json` | Generated catalogue; refresh with `cd cli && go run ./cmd/pin-images [-only name]` (public registries). Do not hand-edit digests |
| `images.go` | `Image`, `Table` (short name -> entry), `Load()` of the embedded JSON |

```sh
cd cli && go test -race ./internal/images
```

`servicesRef` (set by the release's `-ldflags`) replaces the `failcraft-services` dev ref with the released `ghcr.io/<owner>/failcraft-services@sha256:...` ref; `Load` rejects any other shape.

Gotchas: Compose and Kubernetes renderers reference images only through this package. First-party images (`failcraft-services:dev`, `failcraft-patroni:dev`) are built locally (`make services-image`, `make patroni-image`).
