# engine - the Rust engine inside the CLI

`New(ctx, wasm)` instantiates `failcraft-engine-wasi` under wazero; each call runs in a fresh instance (no files, clock or randomness), so results and hashes equal the browser's.

| File | What |
| --- | --- |
| `engine.go` | `Engine`, `New`, calls into the module (JSON in/out) |
| `types.go` | `RunRequest`, `RunOptions`, `HistSummary`, `BucketSnapshot`, `RunSummary`, `EngineInfo`, profile and run-file types mirroring `schema/` |

The wasm bytes come from `assets.EngineWasm()`.

```sh
make cli-wasm && cd cli && go test -race ./internal/engine    # engine_test.go, wasi_test.go
```

Gotchas: `schema/` is the source of truth for the types; seeds are 16-char hex strings.
