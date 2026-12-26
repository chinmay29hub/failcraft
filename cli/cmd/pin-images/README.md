# cmd/pin-images

Maintainer tool: resolves every tag in `internal/images/images.json` to its index digest and download sizes (layers plus config blob), rewriting the file. Reaches public registries.

```sh
cd cli && go run ./cmd/pin-images [-only name] [-file internal/images/images.json]
cd cli && go test ./cmd/pin-images
```

Review the JSON diff before committing. `cli/pin-images` (a 10 MB file in `cli/`) is a stray untracked binary from `go build`, not this source.
