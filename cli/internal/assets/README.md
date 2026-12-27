# assets - what the CLI binary embeds

`go:embed` of everything the binary needs offline: the WASI engine (`dist/engine.wasm`), the static web UI (`dist/web`) and the flash-sale presets, scenarios and profiles (`dist/flashsale`).

## Files

- `assets.go` - `EngineWasm()`, `Web()`, `Sim(name)` over the embedded filesystem. A missing piece fails with the make target that builds it.
- `dist/` - build output, git-ignored except its README.

## Fill `dist/`

```sh
make cli-wasm   # target/wasm32-wasip1/release/failcraft-engine-wasi.wasm -> dist/engine.wasm
make cli-sims   # testdata/flashsale/{presets,scenarios,profiles} -> dist/flashsale
make cli-web    # apps/web/out -> dist/web (builds the engine assets and the site first)
make cli-assets # all three
cd cli && go test ./internal/assets
```

## Gotchas

- Never hand-edit `dist/`; `make cli-sims` deletes and recreates `dist/flashsale`.
- `go test`/`go build` of anything importing `assets` needs `cli-wasm` and `cli-sims` first (`make go-test` does this).
