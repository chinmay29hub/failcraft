# cli/cmd - executables

| Folder | What |
| --- | --- |
| [`failcraft/`](failcraft/README.md) | The product CLI: `up`, `run`, `ui`, `down`, `list`, `export`, `prune`, `doctor`, `calibrate` |
| [`accuracy-report/`](accuracy-report/README.md) | Turns the nightly accuracy JSONL into a Markdown summary and history; used by `make nightly-real` |
| [`pin-images/`](pin-images/README.md) | Re-pins `internal/images/images.json` (digests, sizes); reaches public registries |
| [`pin-charts/`](pin-charts/README.md) | Re-pins `internal/addons/addons.json` (chart sha256, images); reaches public chart repos |

## Build and test

```sh
make cli                          # builds bin/failcraft (-X main.version=$(VERSION))
cd cli && go test -race ./cmd/...
cd cli && go test -race -tags integration ./cmd/failcraft   # needs Docker; make go-integration
```

## Gotchas

- `failcraft` embeds assets from `internal/assets/dist`; build them first (`make cli-assets`).
- Many `cmd/failcraft` tests carry the `integration` tag and start real containers.
- The pin tools are maintainer tools: they change the pinned JSON files, so review the diff.
