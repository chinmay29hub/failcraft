# engine/wasi (`failcraft-engine-wasi`)

WASI binary of the engine for `wasm32-wasip1`, run by the Go CLI through wazero. Single file: `src/main.rs`.

## Usage

`failcraft-engine <cmd>` reads the request on stdin and writes JSON lines on stdout. Commands: `info`, `validate`, `run` (streams updates, stepping 100,000 events per line), `schedule` (real-mode buyer schedule), `real-summary`. Errors go to stderr with a non-zero exit.

No clock, randomness or files are used, so results equal those of the wasm build.

## Build

`make wasi` (output under `target/wasm32-wasip1/release/`). The CLI embeds it via `make cli-wasm` / `make cli-assets` (see `cli/`).

## Depends on

`failcraft-registry`, `failcraft-schema`.

## Contract

Keep this a thin shell over `registry`; the command set is consumed by `cli/internal/engine/`, so changing a command name or output shape needs a CLI change.
